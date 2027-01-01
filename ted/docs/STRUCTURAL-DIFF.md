# Yapısal fark (Structural Diff)

Explorer → **Canlı fark** veya **Commitler** → dosya → **Yapısal fark**.
Normal Git diff varsayılandır ve her zaman geri dönülebilir. Bu ilk sürümde
**Changes** sekmesindeki kaydedilmiş/kaydedilmemiş çalışma ağacı değişiklikleri
karşılaştırılmaz; sadece Git'teki değişmez, doğrulanmış commit blob'ları okunur.

- Java: sınıf/interface/enum/record ve desteklenen metot/constructor bildirimleri.
- TypeScript/TSX: isimli fonksiyon, sınıf, interface, enum, type alias ve
  desteklenen metot bildirimleri. Yerel/anonsuz fonksiyonlar, dinamik isimler,
  bütün dil özellikleri ve tip çözümleme kapsam dışında.
- Aynı dosya içindeki bildirimler kapsam, isim ve tip imzası parmak izi ile
  eşleştirilir. İmza çakışması belirsizdir: ilgili semboller atlanır ve
  sonuç kısmi gösterilir. İsim/başka sınıfa taşıma silme+ekleme olarak
  gösterilir; genel rename/move çıkarımı yoktur. Sadece aynı sözdizimine
  sahip eşleşmiş sembollerin birbirlerine göre sıra değişimi `reordered` olur.
- Sınıf satırı altındaki değişikliği de temsil edebilir; desteklenen metot
  satırları ayrıntıdır. Java alanları, başlangıç blokları ve enum sabitlerinin
  gövdesindeki bazı metotlar ayrı satır olmayabilir: üst sınıf/enum satırı
  değişir. Sembol dışı değişiklikler (ör. import veya üst düzey değişkenler)
  ayrıca uyarı olarak gösterilir. Tüm ayrıntılar için normal Git diff.
- **Olası ad değişimi** (düşük güven): aynı dosya ve aynı kapsamdaki,
  tekil ve somut fonksiyon/metot bildiriminin yalnız isim token'ı
  çıkarıldığında kalan baytları iki commit'te birebir eşitse, ayrı bir aday
  satırı gösterilir. Orijinal `removed`/`added` satırları korunur. Aynı
  parmak iziyle birden çok bildirim (değişmeyen bir bildirim dahil), boş
  veya yalnız yorum gövdesi, constructor, imza bildirimi, başka kapsama
  taşıma, farklı gövde ve kısmi parse bu yaklaşımda aday değildir.
  İsim dışındaki boşluk değişikliği bile adayın çıkmamasına yol açabilir:
  bu yaklaşım bilinçli olarak yanlış eşleştirmeyi azaltır, tüm rename'leri
  bulduğunu veya davranışın değişmediğini iddia etmez.
- Yeni/silinen yolda Git blob'u bulunmayan taraf `source_presence` ile
  açıkça gösterilir; dosya rename/move çıkarımı yapılmaz. Bu bilgi
  desteklenmeyen veya parse edilemeyen dosyalarda da doğrulanmış Git
  kanıtından gelir.
- `layout_only`: AST yapısı ve tüm yaprak token baytları aynı, yalnız token
  arası boşluklar farklıdır. Yorum ve literal değişiklikleri bu kategoriye
  girmez. Bu, **anlamsal/davranışsal eşdeğerlik garantisi değildir**.
- Desteklenmeyen dil, parse hatası, UTF-8/binary veya boyut/derinlik/zaman
  sınırı açık bildirilir. Sınır: her blob 512 KiB, 512 sembol, 250.000 AST
  düğüm ziyareti, 128 derinlik, 850 ms parser/karşılaştırma bütçesi ve süreç başına 2 eşzamanlı parser işçisi. Doluysa parser_busy döner.
  Düğüm/derinlik/simge sınırları sabittir; duvar saati emniyet sınırı
  sistem yüküne göre aynı SHA çifti için `unknown` üretebilir, aynı
  çıktıyı her koşulda garanti etmez. Parse hatasında tahmini sonuç
  dönmez; normal Git diff kullanılır. UI neden kodlarını Türkçe gösterir.

## CLI / MCP / HTTP

`ted project --config ted.toml --key DEMO-12 structural-diff --tree <id> --baseline <live-key> --base-sha <full> --head-sha <full> --path src/A.java`

Tek commit için `structural-commit-diff --commit <sha>` (diğer argümanlar aynı).
MCP: `ted_project_structural_diff`, `ted_project_structural_commit_diff`.
HTTP: `POST /api/project`, `action=structural_diff` veya `structural_commit_diff`.
Aynı backend repo/branch/worktree, canlı ref ve tam SHA'ları doğrular; yalnız
değişiklik listesindeki tek normal dosyanın tam blob OID'lerini okur. Sonuçta
repo kimliği, worktree, canonical Git dosya yolu, base/head ve her konumun
immutable commit revizyonu, satır aralığı, sembol adı/türü ve hash bulunur.
Kaynak metni, literal, AST metni, uzak URL veya token dönmez. Ağ/fetch, shell,
index, Git yazımı, file save yoktur. Sınırlı parse işçisi istek iptalinde
durdurma sinyali alır; ayrıca deadline mevcuttur.
Yanıta eklenen `rename_candidates` (en çok 20 satır) yalnız
`evidence: unique_same_scope_exact_declaration_except_name`,
`confidence: low`, önce/sonra sembol konumları ve her konum için tam
commit SHA/yol taşır; kaynak veya dahili parmak izi yoktur.
`rename_candidate_status: checked|truncated|unavailable`. `checked`
yalnız bu dar kurala göre taramanın tamamlandığını söyler, aday yoksa
"rename yok" anlamına gelmez. PR inceleme özeti v1 değişmedi; karar
vermeden dosyanın yapısal ve normal Git farklarını birlikte açın.

## Parser seçimi ve lisans

[Difftastic](https://github.com/Wilfred/difftastic) (MIT) çok dil destekleyen
insan odaklı sözdizimi diff CLI'ıdır. Bu küçük, typed sembol kanıtı için ikinci
bir EXE gerektirmeden, aynı Tauri/Rust backend'de Tree-sitter kullanıyoruz:

- [Tree-sitter 0.25.10](https://github.com/tree-sitter/tree-sitter/tree/v0.25.10) (MIT)
- [Java 0.23.5](https://github.com/tree-sitter/tree-sitter-java/tree/v0.23.5) (MIT)
- [TypeScript/TSX 0.23.2](https://github.com/tree-sitter/tree-sitter-typescript/tree/v0.23.2) (MIT)

Cargo sürümleri lockfile'da sabit; C parser'lar build sırasında TED'e linklenir.
Lisans metinleri `desktop-assets/licenses/` içinde paketlenir. Ek runtime EXE,
Java SDK, Node veya parser sunucusu gerekmez.

## PR inceleme özeti (Review Summary)

Yapısal farkın tüm değişiklik listesi üzerindeki tek geçişi. Canlı → HEAD
veya tek commit için, tek dosya yerine doğrulanmış değişiklik listesindeki
güvenli normal dosyaların tamamını özetler (hassas yol, symlink, submodule ve
normal olmayan dosyalar listeden elenir, bu liste bu özetin de sınırıdır). Yalnız okur: PR yorumu, otomatik onay, gate, deploy veya Jira yazımı
yoktur; çalışma ağacındaki kaydedilmemiş içerik dahil değildir.

`ted project ... review-summary --tree <id> --baseline <live-key> --base-sha <full> --head-sha <full>`
(tek commit için `review-commit-summary ... --commit <sha>`).
MCP: `ted_project_review_summary`, `ted_project_review_commit_summary`.
HTTP: `POST /api/project`, `action=review_summary` veya `review_commit_summary`.
UI: Explorer → Canlı fark / Commitler → **İnceleme özeti**; dosyaya tıklamak
normal Git diff'i açar.

Sonuç (`schema: ted.review_summary.v1`): repo/branch/baseline, tam base/head
(commit varsa from/to) SHA'ları; her dosya için git durumu, dil, `status`
(structural_diff ile aynı + `not_analyzed`), eklenen/silinen/değişen/sırası
değişen semboller (ad, tür, satır aralığı; kaynak gövdesi, yorum, literal veya
sır dönmez), `hints` ve `test_candidates`.

- `hints` yalnız bu kanıttan türeyen işaretlerdir: `symbols_removed`,
  `symbols_changed`, `unclassified_syntax_changes`,
  `no_conventional_test_changed_in_diff`. Etki, çağıran veya davranış iddiası
  değildir.
- `test_candidates` yalnız **dosya adı kuralı**dır (Java: `FooTest/FooTests/FooIT/FooITCase`
  aynı klasör veya `src/main/java`→`src/test/java` yansıması; TS: `foo.test|spec.ts(x)`
  yanında veya `__tests__/`). Kanıt: `changed_in_diff` (aynı farkta var; `from_sha`/`to_sha`
  ve silindiyse `git_status: deleted`) veya `exists_at_to_revision` (özetin `to_sha`
  revizyonunda — canlı özetinde HEAD, commit özetinde seçilen commit — normal dosya;
  `revision` alanı tam SHA'dır, güncel HEAD'de olduğu iddiası değildir). Arama
  hata verir, süre veya arama sayısı sınırına ulaşırsa aday yok sayılmaz: dosyada
  `test_lookup: incomplete`, özette `lookup_failed`/`time_limit`/`lookup_limit`
  nedeni görünür. Test kapsamı veya testin gerçekten bu sembolü çalıştırdığı
  iddiası yoktur; aday yoksa "test yok" demek de değildir.
- Sınırlar: 60 çözümlenen dosya, 200 listelenen dosya, dosya başına 50 ve toplam
  400 sembol, 120 aday arama. Süre: parse ve aday aramaları tek monotonik 15 sn
  analiz bütçesini paylaşır (bitince kalan dosyalar `not_analyzed`/`time_limit`);
  son snapshot doğrulaması için ayrı 5 sn ayrılır ve doğrulanamazsa özet hiç
  verilmez (fail closed); tüm işlem 30 sn ile sert sınırlıdır. Aşılırsa `status: partial` ve
  `partial_reasons` (ör. `file_limit`, `time_limit`, `symbol_limit`,
  `incomplete_files`); parse hatası, desteklenmeyen dil ve `parser_busy` dosya
  satırında açıkça görünür. Branch HEAD, canlı ref veya worktree değişirse tüm
  özet hata verir (bayat kanıt döndürülmez).
- Normal Git diff, hash ve onay/approval mekanizmaları değişmez.
