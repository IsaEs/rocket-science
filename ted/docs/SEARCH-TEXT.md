# `ted project search-text`

Doğrulanmış tek worktree içinde **literal, büyük/küçük harf duyarlı** metin arama.
Salt okunur, indekssiz; HTTP (`POST /api/project`, `action: search_text`),
`ted project search-text` ve MCP `ted_project_search_text` aynı işlemdir.
Sembol/regex yok. Explorer'ın "Kod ara" sekmesi aynı API'yi kullanır (sonuç satırına tıklayınca editör o satırda açılır; kısmi/atlanan/eski durumları gösterilir).

## Ne taranır

- Tek `git ls-files --cached --others --exclude-standard` envanteri; Explorer'ın
  yol kuralları (`.env*`, anahtar dosyaları, `node_modules`, `.git` vb. yok).
- Yalnız `.java .rs .ts .tsx`. Git'in kendi ignore kuralı kazanır: **tracked olsa
  bile** `.gitignore` ile eşleşen dosyalar (ör. zorla eklenmiş `build/`) taranmaz
  (`skipped.ignored_tracked`). Dizin adı varsayımı yoktur.
- Her dosya capability `Dir` ile açılır: symlink/junction izlenmez, tek linkli
  normal dosya, en çok 512 KiB, NUL içermez, geçerli UTF-8.

## Sınırlar ve süre politikası

Tek bütçe (2 sn) envanter + tarama + hit doğrulaması + son kimlik kontrolünü
kapsar; her aşama yalnız **kalan** süreyi alır: envanter Git çağrıları bütçeyle
sınırlıdır (aşılırsa hiçbir şey aranmaz, `partial`, `time`), tarama bütçenin
3/4'ünde durur, son kimlik kontrolü `bütçe - geçen süre` kadar zaman alır ve
zaman kalmadıysa hit'ler `time` ile reddedilir. Bu **işbirlikçi (cooperative)**
bir son tarihtir, sert gerçek zamanlı SLA değildir: başlamış bir disk okuması
veya işletim sistemi duraklaması süreyi aşabilir; ama aşıldıktan sonra tamamlanan
hiçbir doğrulama güvenilmez ve hit döndürülmez.

Bayt bütçeleri gerçek okunan baytı sayar: tarama 48 MiB, doğrulama için yeniden
okuma 16 MiB (toplam ≤ 64 MiB). Okuma, kalan bütçeden fazlasını (en çok +1 bayt
sentinel) asla okumaz; tarama sonrası büyüyen dosyalar da gerçek okunan baytla
sayılır (`revalidated.bytes`). Diğer sınırlar: en çok 20.000 dosya, dosya başına
20 hit, sonuç limiti 1-200. **Serileştirilmiş tüm yanıt** (zarf dahil) <= 128 KiB;
sığmayan sondaki hit'ler atılır (`output`), zarf tek başına sığmazsa hata verilir.
Son kimlik kontrolü iki küçük Git çağrısıdır (HEAD, branch); dosya başına Git
çağrısı yoktur.

## Doğrulama

Her hit `path/line/col/revision` taşır (`revision`, `read`'in döndürdüğüyle aynı).
Dönmeden önce hit'li dosyalar yeniden okunur; revision değişmişse hit atılır
(`stale`), bütçe yetmediği için doğrulanamayan hit de atılır (`unverified`).
Worktree dizin kimliği, HEAD veya branch taramadan sonra değiştiyse **tüm** hit'ler
reddedilir (`tree_changed`), dosyalar aynı kalsa bile.

## Tamamlanmışlık

`complete: true` yalnız şu durumda: `partial_reasons` boş, `stale`/`unverified` sıfır
ve okunamayan/büyük/ikili/UTF-8 olmayan/okuma sırasında değişen dosya yok.
`complete: false` ise sonucu "yoktur" kanıtı olarak kabul etmeyin; `skipped` ve
`partial_reasons` bakılmalı (UTF-8 olmayan, örneğin Windows-1254, dosyalar
`non_utf8` olarak sayılır).

## Redaksiyon sınırı

Secret benzeri satırlar (`password`, `secret`, `token`, `api key`, `authorization`,
`bearer`, `credential`, `private key`, `access key` ve bir atama/çağrı/tırnak işareti)
ve bir önceki satırdan devam edenler **tamamen** gizlenir (`masked: true`). Bu
en iyi çaba korumasıdır: rastgele kaynak kodun secret içermediğini garanti etmez,
aşırı gizleme olabilir (ör. `token == EOF`). Sorgu yanıtta tekrar edilmez, hata
mesajlarına ve loga yazılmaz. Ayrıca `ted project read` dosyanın tamamını
döndürür; redaksiyon yalnız arama özetleri içindir. TED veriyi dışarı göndermez;
sonuçlar kullanıcının bağladığı ajana gider.
