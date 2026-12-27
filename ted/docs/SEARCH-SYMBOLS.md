# `ted project search-symbols`

Doğrulanmış tek worktree içinde **sembol tanımı** arama: sınıf, arayüz, enum,
record, annotation, tip takma adı, namespace, metot, yapıcı ve fonksiyon.
Salt okunur, indekssiz; HTTP (`POST /api/project`, `action: search_symbols`),
`ted project search-symbols` ve MCP `ted_project_search_symbols` aynı işlemdir.
Explorer'ın "Kod ara" sekmesinde "Sembol" seçeneği aynı API'yi kullanır.

```
ted project --config ted.toml --key EXAMPLE-12 search-symbols --tree <tree-id> --query OrderService --kind class --limit 20
```

## Ne yapar, ne yapmaz

- Ad eşleşmesi büyük/küçük harf duyarsız alt dizgedir; `Outer.method` gibi
  noktalı sorgu kapsayıcı adıyla birlikte eşleşir. Sıra: birebir, birebir
  (harf duyarsız), önek, alt dizge; sonra yol ve satır.
- Tree-sitter yalnız **Java, TypeScript ve TSX** için tanımın yerini bulur.
  Derleyici, tip çözümleyici veya referans bulucu değildir: kullanım yeri,
  çağıranlar, ters bağımlılık yoktur.
- Kapsam: dosya/sınıf/namespace düzeyindeki tanımlar. Metot/fonksiyon
  gövdelerine girilmez (yerel sınıflar, iç fonksiyonlar yok). TypeScript'te
  `const f = () => …` fonksiyon, sınıf alanındaki ok fonksiyonu metot sayılır.
- Adlar yalnız statik şekillerden gelir (düğüm türü izin listesi): kimlik, birleştirici Unicode
  işaretli ad, tırnaklı TypeScript üyesi (`"pay-now"`), hesaplanan üye
  (`[Symbol.iterator]` gibi düz kimlik/üye zinciri), `#özel`. Çağrı, nesne, desen (destructuring) veya varsayılan değer içeren adlar hiçbir ham metin döndürülmeden `unresolved` sayılır. Java record'un kompakt yapıcısı yapıcı sayılır.
- Yanıtta kaynak satırı/gövdesi yoktur; yalnız ad, tür, kapsayıcı, konum. Bu
  yüzden satır maskeleme uygulanmaz. Ancak sembol, kapsayıcı ve dosya adları
  da hassas olabilir; sonuçlar kullanıcının bağladığı ajana gider, TED bunu
  süzmez.

## Her sonuçta

`path`, `line` (ad satırı), `end_line`, `name`, `kind`, `container`
(nitelikli kapsayıcı veya `null`), `language`, `match`, `revision` (`read` ile
aynı) ve `dirty` (dosya Git'e göre değişmiş/izlenmiyor mu; durum okunamazsa
`null`). Yanıt düzeyinde `tree` (kimlik, branch, head) ve `snapshot`
(`head`, `branch`, `dirty_known`, `dirty_files`).

## Açıkça söylenen eksikler

`complete: true` yalnız şu durumda: `partial_reasons` boş, `stale`/`unverified`
sıfır ve okunamayan/büyük/ikili/UTF-8 olmayan/okuma sırasında değişen/ayrıştırılamayan
dosya yok. Aksi halde sonucu "yoktur" kanıtı saymayın.

- `skipped.parse_error`: adı geçen ama sözdizimi hatalı (tree-sitter kurtarmak
  zorunda kaldığı) dosyalar. Tahmin edilmez, `complete` false olur. Adı hiç
  içermeyen dosyalar ayrıştırılmaz ve sayılmaz (kesin ön süzgeç).
- `skipped.unresolved`: adı çözülemeyen, kapsayıcısı 512 baytı aşan ya da çok
  karmaşık (250.000 düğüm / 64 seviye) tanımlar ve dosyalar. Bunların içindeki
  üyeler üst düzeyde gösterilmez; yoklukları sayılır ve `complete` false olur.
- `unsupported_language_files`: Java/TS/TSX dışında bilinen kaynak dilleri
  (Rust, Kotlin, Python, Go, JS …); bu dosyalardaki tanımlar sonuçta yoktur.
  `complete`'i değiştirmez; dil kapsamı sınırıdır, hata değil.
- `partial_reasons`: `time`, `bytes`, `inventory`, `limit` (daha çok eşleşme
  var), `candidates` (2000 aday, sıralama eksik olabilir), `output`, `stale`,
  `tree_changed`.

## Güvenlik ve sınırlar

`search-text` ile aynı hat: tek Git envanteri (artı bir `status`), ignored
tracked dosyalar dışarıda, capability `Dir` ile symlink/junction izlemeyen
tek-linkli normal dosya, dosya başına 512 KiB, 20.000 dosya, tarama 48 MiB,
her hit için yeniden okuma + revision karşılaştırması (16 MiB), son
dizin/HEAD/branch kontrolü, tek 2 sn bütçe, serileştirilmiş yanıt ≤ 128 KiB.
Ek: dosya başına en çok 250.000 düğüm ve 64 iç içe seviye. Ad süzgeci ve tür
süzgeci ağaç gezilirken uygulanır; belleğe yalnız eşleşenler (en çok 2.000
aday, her biri kısa ad ve ≤512 bayt kapsayıcı) alınır. Ayrıştırma bütçe
dolunca ya da istek düşünce (istemci gitti/iptal) bir sonraki düğümde durur.
Aynı anda en çok 2 sembol taraması çalışır; diğerleri en çok 2 sn bekler,
sonra "meşgul" hatası verir. Sorgu 1-128 bayt, boşluk/kontrol karakteri yok, `kind`
ve `limit` (1-200, varsayılan 50) doğrulanır; hata mesajları sorguyu yazmaz.
Arama hiçbir şey yazmaz ve indeks/önbellek tutmaz; yeni bağımlılık yoktur
(Tree-sitter ve grammar'lar structural-diff ile ortaktır).

## Ölçüm

Report-only sentetik 500/2000/20000 dosya: bkz. `docs/PERFORMANCE-BASELINE.md`.
Reflex / fff / ast-grep değerlendirmesi: bu ilk teslimde zorunlu EXE/daemon
eklenmedi; kazanım ölçümle gösterilmedi (aşağıdaki bölüm).

## Reflex / fff / ast-grep değerlendirmesi (kısa)

Kaynak: `code-intelligence` pilot planı (README/Cargo/crates.io okuması; hiçbir
harici binary indirilmedi veya çalıştırılmadı, bu PR'da da çalıştırılmadı).

| Aday | Lisans | Bu PR için karar |
|---|---|---|
| ast-grep (`ast-grep-core`) | MIT | Eklenmedi. Tree-sitter zaten bağımlılık (structural-diff); sembol bulmak için ek kütüphane gerekmedi. Kalıp tabanlı yapısal arama (referans, çağrı) gerekirse sonraki dilim. |
| fff (`fff-search`) | MIT | Eklenmedi. İndekssiz tarama 20.000 dosyada ≈0,5 sn (aşağıdaki Linux ölçümü); kazanç ölçülmedi. |
| Reflex | README: MIT, Cargo: MIT OR Apache-2.0 | Eklenmedi. Kalıcı indeks (worktree içinde `.reflex/`), ayrı süreç ve ağır bağımlılık; referans/test bulma ihtiyacı doğmadan ölçüm gerekçesi yok. |

Kural değişmedi: ölçülmüş kazanç yoksa zorunlu EXE veya daemon eklenmez; harici
indeks hiçbir zaman worktree içine konmaz ve her hit bu belgedeki yoldan yeniden
doğrulanır.

## Ölçüm (Linux bulut, release, report-only)

Sentetik Java corpus, 20 ölçüm; "limit" = sonuç limiti nedeniyle erken duran,
"kısmi" = süre/aday sınırında kesilen. Windows sayıları CI'daki **Performance
baseline** workflow'unun `search-symbols.json` artefaktındadır.

| Dosya | Senaryo | p50 / p95 (ms) | Durum |
|---|---|---|---|
| 2.000 | nadir ad | 106 / 108 | tam |
| 2.000 | her dosyada geçen ad | 519 / 523 | limit (50) |
| 2.000 | olmayan ad | 104 / 108 | tam |
| 20.000 | nadir ad | 472 / 477 | limit (50) |
| 20.000 | olmayan ad | 449 / 521 | tam (tek aykırı 1,3 sn) |
| 20.000 | her dosyada geçen ad | 703 / 712 | kısmi: `candidates`, ilk 2.000 dosya |

Ayrıştırma yalnız adı içeren dosyalarda yapılır; en pahalı durum adın her
dosyada geçmesidir ve 2.000 adayda kısmi olarak açıkça işaretlenir.

## Anlık görüntü anlamı

`dirty` ve `snapshot.dirty_*` taramanın **başındaki** Git durumudur; ignore
kuralları da aynı anda okunur. Sonradan yalnız dosya baytları (revision), HEAD
ve branch yeniden doğrulanır. Taramadan sonra ignore/index/dirty durumu değişir
ve dosya baytları aynı kalırsa bu yakalanmaz; ignore'u güvenlik politikası
olarak kullanmayın. Envanter süresi dolarsa yanıt aynı şemayı taşır, bilinmeyen
değerler (`matched`, `unsupported_language_files`) açıkça `null` olur.
