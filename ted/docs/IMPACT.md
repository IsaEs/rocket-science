# `ted project impact`

Tek bir **sembol adı** için kanıta bağlı etki ve test adayları. Doğrulanmış tek
worktree'de salt okunur, indekssiz; HTTP (`POST /api/project`, `action: impact`),
`ted project impact` ve MCP `ted_project_impact` aynı işlemdir.

```
ted project --config ted.toml --key EXAMPLE-12 impact --tree <tree-id> --symbol OrderService --limit 50
```

## Ne yapar

`search-symbols` ile aynı hat (tek Git envanteri, capability `Dir` okuması, tek
2 sn bütçe, hit başına yeniden doğrulama, son HEAD/branch kontrolü, en çok 2
eşzamanlı tarama). Java/TS/TSX dosyalarında adı **tam sözcük** olarak içeren
dosyaları bulur; Tree-sitter hangi geçişlerin tanımın kendisi olduğunu söyler.

Her sonuç bir `role` taşır:

- `definition`: tanım yeri (`kind`, `container`, `line`, `end_line`).
- `test`: test yolu sayılan dosya (`src/test/`, `*Test|Tests|IT|ITCase.java`,
  `*.test.ts`, `*.spec.ts`, `__tests__/`).
- `reference`: diğer dosyalar.

`evidence`: `import` (satır `import ` ile başlıyor), `word` (tam sözcük
geçişi), `name_convention` (test dosyasının adı, tanım dosyasının adının
`Test/IT/.spec` eki çıkarılmış hâliyle aynı; dosyada sembol geçmese de listelenir,
`revision` yoktur).

`confidence` yalnız `medium` veya `low`; `high` yoktur. `medium` yalnız
`unique_declaration_proven: true` iken: tam olarak **bir** tanım (aynı kapsamdaki
overload'lar da çoklu sayılır), revalidation'dan sonra hâlâ geçerli, ve sonucu
gizleyebilecek kesik/ayrıştırılamayan/okunamayan/stale bir şey yok. Üstüne
(import ya da ad kuralı) kanıtı gerekir. Aksi her aday `low`.

`name_convention` adayları da önce ignore/normal-dosya/symlink/okunabilirlik
denetiminden geçmiş, içeriği okunmuş ve `revision` ile yeniden doğrulanmış
dosyalardır; atlanan (ignored, silinmiş, symlink) dosyalar sonuca girmez.

Bellek: tanım başına dosya 20, toplam 400, dosya başına 20 satır, 2.000 aday
dosya, 5.000 test dosyası ile sınırlıdır; aşılırsa `partial_reasons: candidates`.
JSON yalnız dönen satırlar için üretilir.

## Ne yapmaz (açıkça)

Çağrı grafiği, tip çözümü, kapsama (coverage) yoktur. Aynı ad başka bir sembol,
yorum veya string içinde olabilir. Diğer diller, yansıma, üretilmiş kod, çok
satırlı TS import listeleri eksik kalabilir. Yanıtta kaynak metni yoktur; yalnız
yol, satır (en çok 5/dosya), kanıt türü.

- `status: "unknown"`: tanım bulunamadı; tüm güven `low`.
- `ambiguous: true`: birden çok tanım yeri; tüm güven `low`.
- `complete: false` / `partial_reasons` / `skipped.parse_error`: sonuç "etkilenmez"
  kanıtı değildir. Ayrıştırılamayan dosyalar tahmin edilmez, sayılır.
- Sıfır aday bile `complete: true` değilse "etki yok" demek değildir.

## Kullanım

PR özetindeki (`review_summary`) değişen sembol adlarıyla tek tek çağrılır; bu işlem
yazma, test çalıştırma, Jira, yorum veya onay yapmaz.
