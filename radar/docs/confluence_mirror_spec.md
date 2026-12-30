# Confluence yerel aynası ve wiki katmanı

Durum: Faz 1 (ayna, PR #31), Faz 2 (graf) ve Faz 3 (wiki) uygulandı. Eski ayna taşıma (`migrate`) ve süslemeli tablo desteği eklendi. Toplu yenileme (`sync`), taşınan sayfaları izleme ve silinenleri `_stale/` altına alma eklendi.

## Hedef

Confluence sayfalarını yerelde markdown olarak tutmak, harici ajanların (Copilot, Claude Code vb.) bu dosyalarla çalışmasını sağlamak ve değişiklikleri sürüm kontrollü geri göndermek. Üstüne ajan tarafından beslenen bir bilgi katmanı (wiki, zihinsel model, graf) eklemek.

Kurallar: radar saf Rust CLI, yapay zeka çağırmaz. Ajan yalnızca dosyaları okur ve yazar. Şirkete özel ad, host, space anahtarı kodda yoktur.

## Klasör yapısı (wildgoose aynasıyla uyumlu)

```
<ayna>/
  .radar-mirror          # işaretçi (schema, kaynak sayfa listesi)
  _index.json  _index.md # sayfa listesi, bağlantılar (otomatik)
  _stale/                # Confluence'ta kaybolan sayfalar (silinmez, taşınır)
  <kök-sayfa>/
    page.md              # düzenlenebilir taslak
    raw.xhtml            # son çekilen storage (baseline), elle değiştirilmez
    raw-blocks.json      # markdown'a çevrilemeyen blokların XHTML'i
    meta.json            # id, başlık, sürüm, üst sayfalar, özetler
    outline.md           # başlık ağacı
    <alt-sayfa>/...      # alt sayfa = alt klasör
```

Her sayfa bir klasör, hiyerarşi Confluence ağacıyla aynı. Klasör adı başlığın ASCII sluğıdır (Türkçe harfler çevrilir), aynı üst altında çakışırsa `-<id>` eklenir.

## page.md biçimi

Başında YAML ön yazı: `id`, `title`, `version`, `space`. `title` değiştirilirse push sayfayı yeniden adlandırır; diğerleri bilgi amaçlıdır.

Gövde sade markdown: başlıklar, paragraflar, `**kalın**`, `*italik*`, `` `kod` ``, `[bağlantı](url)`, iç içe listeler, tablolar (başlık satırlı), alıntı, `---`, kod bloğu.

Makrolar, resimler, panoller, stil öznitelikli öğeler markdown'a güvenle çevrilemez. Bunlar tek satırlık işaretçiyle temsil edilir:

```
<!-- radar:raw R3 | ac:structured-macro code | önizleme metni -->
```

İşaretçinin içeriği `raw-blocks.json` içinde durur. Ajan işaretçiyi taşıyabilir veya silebilir (silmek için `--allow-removals` gerekir), içeriğini değiştiremez.

Bir blok yalnızca "gidiş-dönüş" testini geçerse markdown olur: XHTML → markdown → XHTML sonucu özgün bloğun kanonik biçimiyle birebir aynı olmalı. Geçmeyen blok kendiliğinden işaretçiye döner. Böylece push sırasında sessiz içerik kaybı olmaz.

## Komutlar (Faz 1)

| Komut | Ne yapar |
|---|---|
| `radar confluence pull <id> --out <klasör>` | Sayfayı ve alt ağacını çeker (`--no-children`, `--depth N`). Yerelde değiştirilmiş sayfanın üstüne yazmaz (`--overwrite-dirty` ile yazar). |
| `radar confluence sync` | `.radar-mirror` içindeki tüm kaynakları sırayla alt ağaçlarıyla çeker (`--depth N`, `--overwrite-dirty`). Bir kaynağın hatası diğerlerini durdurmaz; rapor yine yazılır ve çıkış kodu 2 olur. |
| `radar confluence status [klasör]` | Aynadaki sayfalar (üst zinciri ve space dahil), yerel değişiklik durumu ve `_stale/` altındaki sayfa sayısı. `--remote` uzak sürüm farkını da gösterir. |
| `radar confluence find <terim> [klasör]` | Aynada büyük/küçük harf duyarsız arama. |
| `radar confluence show <id veya klasör>` | Yerel sayfa: meta, üst zinciri, alt sayfalar, değişiklik durumu ve page.md. Ağ gerekmez. |
| `radar confluence diff <id veya klasör>` | page.md ile son çekilen sürümün (raw.xhtml) Markdown hali arasında satır farkı; 2 satır bağlam. Ağ gerekmez. |
| `radar confluence push <id veya klasör> [--dry-run]` | page.md'den XHTML üretir. Uzak sürüm aynadaki sürümden farklıysa durur (`--force` ile aşılır). Silinen işaretçi varsa `--allow-removals` ister. Başarıdan sonra baseline yenilenir. |

Ayna klasörü: `--out`, yoksa `RADAR_MIRROR_DIR`. Bilinçli olarak varsayılan yol yok.

Faz 1'de olmayanlar: ek/resim indirme, push ile taşıma (move) ve yeni sayfa oluşturma. Bunlar sonraki küçük adımlar.

## Taşınan, yeniden adlandırılan ve silinen sayfalar

Alt ağaçla yapılan her `pull` (ve `sync`) aynayı Confluence ağacına uydurur:

- **Taşınan ya da adı değişen sayfa:** klasörü alt klasörleriyle birlikte yeni yerine (yeni üst sayfanın klasörü + yeni başlığın slugı) taşınır. Aynı üst altında aynı başlıkla duran sayfa yerinde kalır, çakışma son eki (`-<id>`) korunur. Hedef doluysa `-<id>` eklenir. Yerel değişiklik taşımada kaybolmaz. Raporda `moved: [{id, from, to}]`.
- **Kök sayfa** klasörü yeniden adlandırılmaz; kaynağın klasör adı sabittir.
- **Bu çekimde görülmeyen sayfalar:** kökün altında olup ağaçta çıkmayan her sayfa tek tek Confluence'a sorulur. 404 ya da `trashed` ise silinmiş sayılır; kökün dışına ve aynadaki hiçbir kaynağın altına taşınmışsa `moved_out` sayılır. İkisinde de klasör silinmez, `_stale/<eski yol>` altına taşınır ve içine `stale.json` (id, başlık, eski yol, neden, yerel değişiklik var mı) yazılır. Raporda `stale: [{id, from, to, reason, dirty}]`.
- Derinlik sınırı yüzünden görülmeyen ama hâlâ kökün altında olan sayfalar ve aynadaki başka bir kaynağın altına taşınan sayfalar yerinde kalır; o kaynağın çekimi onları yerine koyar.
- `--no-children` ile çekimde bu denetim yapılmaz.
- `_stale/` altı sayfa listesine, aramaya, grafa ve push'a girmez. Wiki notları kaynaklarını yol değil sayfa kimliğiyle tuttuğu için klasör taşıma notları bozmaz; silinen kaynak `wiki lint`'te görünür.

## Faz 2: graf (deterministik, yapay zekasız)

`radar confluence graph build`: aynadaki sayfalardan düğüm ve kenar dosyaları üretir.

- Düğümler: sayfa, başlık bölümü, Jira anahtarı, dış bağlantı.
- Kenarlar: üst-alt, sayfa → sayfa bağlantısı (`ri:page`, markdown bağlantısı), sayfa → Jira anahtarı, bölüm → sayfa.
- Çıktı: `_graph/nodes.jsonl`, `_graph/edges.jsonl` (ajan doğrudan okur). Hızlı sorgu için aynı veri redb dosyasına da yazılır (zaten bağımlılık).
- `radar confluence graph neighbors <id> [--depth N]`, `graph path <a> <b>`, `graph orphans`, `graph broken-links`.

## Faz 3: wiki ve zihinsel model katmanı

Ayna Confluence'ın kopyasıdır ve salt "kaynak"tır. Üstüne ajanın yazdığı bilgi dosyaları gelir:

```
<ayna>/_wiki/
  index.md               # ajanın tuttuğu içindekiler
  concepts/<ad>.md       # kavram/servis/süreç notları
  model.md               # zihinsel model: sistemin kısa özeti, varsayımlar, boşluklar
  log.md                 # ajan çalışma günlüğü
```

Her wiki dosyasının ön yazısı kaynaklarını sayfa kimliği ve sürümüyle listeler (`sources: [{page: 123, version: 7}]`). `radar confluence wiki lint` şunları denetler: kaynak sayfa kayboldu mu, kaynak sürümü ilerledi mi (not bayat), `[[kavram]]` bağlantıları çözülüyor mu, hiçbir yere bağlanmayan not var mı. `wiki stale` bayat notları ajana iş listesi olarak verir. Yazmayı ajan yapar, denetimi radar yapar. `_wiki` içindeki dosyalar push edilmez (isteğe bağlı olarak `wiki publish` ileride).

## Ortak beyin: kullanılan teknikler

Ayna + graf + wiki tek bir "beyin" klasörüdür; ted, pist ve harici ajanlar aynı dosyaları okur. Son dönem ajan belleği çalışmalarından (kalıcı bellek, çift zamanlı geçerlilik, kanıta dayalı bağlam, kendi kendini denetleyen ontoloji) alınan ilkeler, yapay zekasız ve dosya tabanlı biçimde uygulandı:

| Teknik | Burada nasıl |
|---|---|
| Derlenmiş wiki (ham kaynaktan türetilmiş, bağlantılı notlar) | `_wiki/concepts/*.md`, `[[bağlantı]]`, `index.md`, `model.md`; ajan yazar |
| Kanıt/köken (provenance) | Her not `sources: page:ID@SÜRÜM` taşır; kaynaksız not hatadır |
| Zamansal geçerlilik | `valid_from`/`valid_until` ve kaynak sürümü; `wiki stale` bayatları verir |
| Kendi kendini denetleme | `wiki lint` (kaynak yok, sürüm eski, kırık `[[ ]]`, dizinde yok) çıkış kodu 1 verir |
| Graf katmanı | `_graph/nodes.jsonl` + `edges.jsonl`: sayfa, bölüm, Jira anahtarı, site; `parent_of`, `contains`, `links_to`, `mentions_jira` |
| Yansıtma günlüğü | `_wiki/log.md`: ajan her oturumda ne okuduğunu ve neyin belirsiz kaldığını yazar |
| Ajan sözleşmesi | `_wiki/SCHEMA.md` ajana kuralları verir (`wiki init` yazar) |

Ted'in diğer araçları (ted, pist) aynı klasöre kendi türettiği bilgiyi `_wiki/` altında aynı biçimle ekleyebilir; denetimi tek yerden (`wiki lint`) yapılır.

## Komutlar (Faz 2, 3 ve taşıma)

| Komut | Ne yapar |
|---|---|
| `radar confluence graph build [--jira-projects A,B]` | Grafı üretir; aynada olmayan sayfaya giden bağlantıları `_graph/broken-links.json` yazar |
| `graph neighbors <id> [--depth N]`, `graph path <a> <b>`, `graph orphans`, `graph broken-links` | Sorgular (id: `123` veya `page:123`, `jira:KEY-1`) |
| `radar confluence wiki init \| lint \| stale` | İskele, denetim, bayat not listesi |
| `radar confluence migrate [--apply]` | Eski biçimdeki aynayı (`.tkdoc-mirror`) taşır. Ağ gerekmez; yerel `raw.xhtml`'den yeniden üretir, eski `page.md`'yi `page.legacy.md` olarak yedekler, eski işaretçiyi silmez |

Taşımayı radar yapar (ted değil): biçimin sahibi radar'dır, ted yalnızca radar'ı çağırır ve ağ gerektirmez. Eski ayna üzerinde `pull/status/push` çalıştırılırsa radar durur ve `migrate` önerir.

## Süslemeli tablolar

`class`, `colgroup`, hücre öznitelikleri olan tablolar markdown tablo olarak düzenlenir, önlerine `<!-- radar:tpl T1 -->` işaretçisi konur. Push sırasında yeni satırlara şablondaki öznitelikler konum eşlemesiyle uygulanır, `colgroup` ve tablo öznitelikleri korunur. Fazladan eklenen satır/sütunlar süssüz olur.

## Yerel okuma güvenliği (P1, aşama A)

`show`, `find`, `status` (yalnız **--remote olmadan**) ve `diff` açık bir
`--mirror <klasör>` / `RADAR_MIRROR_DIR` ile çalışır; profil/uzak sunucu,
token, HTTP istemcisi ve cache kurulumu gerektirmez. Geçerli şema 2
`.radar-mirror` işaretçisi aranır; okuma hiçbir dosyayı yazmaz, ayna taşımaz,
çekmez veya eşitlemez.

- Sayfa yolu seçili kökün içinde olmalıdır. Dışarıdaki cwd klasörü veya
  mutlak yol, `..`, symlink/junction/Windows reparse noktaları, hardlink dosyalar,
  `_stale`/`_wiki` gibi ayrılmış dizinlerden sayfa okuma reddedilir.
  `show` ve `diff` sayfa ID ile istenirse eksik veya yinelenen kimlikli
  taramada hata verir; güvenilir açık ayna içi sayfa yolu kullanılabilir.
  Unix inode/cihaz ve link sayısı; Windows açılmış dosya tanıtıcısının
  volume/128-bit file ID ve link sayısı yeniden denetlenir. Bu kanıtı vermeyen
  dosya sistemi okuma için reddedilir.
- Tarama en çok 20.000 kayıt, 2.000 sayfa, 64 klasör derinliği ve toplam
  32 MiB dosya okuması (boyut değişikliğini denetleyen tek ek bayt hariç),
  4 KiB göreli yol; işaretçi 256 KiB, sayfa metası 64 KiB, sayfa metni
  ve XHTML ayrı ayrı 1 MiB. Durum satırları 4 MiB, alt sayfa listesi 2 MiB
  kodlanmış öğe bütçesine tabidir. Sonuçlar sınır, eksik/geçersiz dosya veya erişim
  hatasında `complete: false`, `issue_count`, en çok 64 göreli yol/sorun,
  `entries_scanned` ve `bytes_read` ile döner. `dirty: null`
  bilinmeyen durumu belirtir; `dirty_unknown` ve `stale_complete` sayaçları
  eksiksiz/temiz olduğu varsayımını engeller. Yerel durum
  `remote_checked: false` ile uzak sürüm hakkında kanıt vermediğini gösterir.
- `find`: limit 1–1.000, boş olmayan en çok 4 KiB terim, 2 MiB kodlanmış
  eşleşme bütçesi; sınır için `limit_reached` / `output_limited` ve
  `complete: false`. Eşleşme satırı/başlığı 4 KiB ile sınırlanır; UTF-8
  sınırında kısaltılır ve açık bayrakla belirtilir.
- `diff`: `raw.xhtml` hash'i son çekilen `baselineHash` ile eşleşmeli.
  XHTML dönüşümü 64 iç içe seviye ve 50.000 token; fark girdisi 50.000
  toplam satır ve mevcut 16 milyon LCS hücre sınırı ile sınırlı.
  Hesaplanamayan fark `too_large` ve `added/removed: null` verir;
  2.000 satır / 1 MiB metin çıktı sınırında `truncated: true` ve
  `complete: false` olur (hesaplandığı durumda sayılar tamdır).
- Kısmi hata/başarısız fark hesabı çıkış kodu 3 ve korunmuş JSON/metin
  kanıtı; bilinçli arama/çıktı sınırı hata değildir ama tamlık bayrağı
  yine false. Geçersiz kök/yol/kimlik veya okunamayan tek hedef hata kodu
  döndürür. Bu kontroller seçili yerel depoyu okuma sınırlarıdır;
  eşzamanlı kötü niyetli dosya sistemi değişikliklerine karşı izolasyon
  mekanizması veya anlık snapshot garantisi değildir.

Bu aşama mevcut dört **CLI** komutunu kapsar; MCP/UI yerel okuma parity,
indeks performansı, uzak `status --remote`, graph/wiki, pull/push/sync/migrate
ve eşzamanlı düzenleme sözleşmeleri ayrı aşamalardır. Var olan ayna biçimi
değişmez; mevcut ayna üzerinde otomatik işlem yapılmaz.

### Aşama B: isteğe bağlı ajan CLI/MCP okuma yetkisi

Ajan okuması, açık yerel yetki verilmediğinde **varsayılan olarak kapalıdır**.
Uzak Confluence ayarları/token kullanımı bunu kendiliğinden etkinleştirmez.
Seçili profilin kullanıcı tarafından düzenlenen `settings.json` kaydında:

```json
{
  "confluence_local": {
    "enabled": true,
    "root": "D:/Projects/example-confluence-mirror"
  }
}
```

Bu yalnızca örnektir; mevcut aynayı taşımaz veya değiştirmez. Kullanıcı ayrıca
her yeni MCP sürecinde aynı kesin mutlak kökü açıkça onaylar:

```powershell
radar --profile example mcp --allow-local-mirror "D:/Projects/example-confluence-mirror"
radar --json --profile example confluence local-search "terim" --limit 20 --confirm-root "D:/Projects/example-confluence-mirror"
radar --json --profile example confluence local-page 123 --start-line 1 --line-count 40 --confirm-root "D:/Projects/example-confluence-mirror"
```

Onay yolu alternatif klasör seçmez; profilin tanımladığı mutlak yolla
birebir eşleşmelidir, yoksa süreç/komut reddedilir. MCP başlangıçta geçerli
ayna kökünü doğrular; profil adı, kanonik yol ve açılmış kök klasörünün
cihaz/dosya kimliğini oturum boyunca sabitler. Kök aynı yol altında farklı
bir dizinle değiştirilirse veya bağlantıya dönüşürse okuma reddedilir;
kimliği doğrulanamayan dosya sisteminde ajan erişimi açılmaz. Kök/profil
MCP çağrı argümanı değildir. Daha geniş bir kökü settings.json'a sonradan
yazmak çalışan MCP'nin yetkisini genişletmez. Kapatmak/değiştirmek için MCP
sürecini durdurup yeniden başlatın. `--allow-local-mirror` olmadan yerel
ajana özel araçlar MCP listesinde görünmez ve adını tahmin etmek erişim vermez.

- `confluence_local_search`: yalnız terim (en çok 256 UTF-8 bayt) ve 1–50
  eşleşme; sonuçlar sayfa kimliği, başlık, son aynalanan sürüm, mevcut yerel
  içeriğin SHA-256'sı, dirty durumu ve sınırlı satır alıntısı taşır.
- `confluence_local_page`: yalnız kesin sayısal sayfa kimliği, başlangıç
  satırı ve 1–100 satır; `next_line` ile devam edilebilir. Dosya yolu,
  ham XHTML veya sınırsız gövde isteme argümanı yoktur. Bilinmeyen alan
  (root/profile/path dahil) reddedilir.
- Her iki yeni dar kapsamlı okuma da Aşama A sınırlarını kullanır;
  alıntı başına 1 KiB, toplam kodlanmış öğe 64 KiB ile sınırlanır.
  `remote_checked: false` ve `version` sadece son aynalanmış sürümü,
  `content_sha256` mevcut yerel Markdown baytlarını ifade eder.
  Alıntı/sonuç sınırı açık bayrakla ve `complete: false` ile belirtilir;
  okunamayan veya güvensiz dosya/tarama ise ayrıca `issue_count` taşır,
  CLI kısmi çıkış kodu 3 ve MCP `isError: true` içinde aynı JSON kanıtını
  verir. Kesin ID doğrulanamıyorsa hiçbir sayfa alıntısı verilmez.
- Opt-in yalnız kullanıcının seçtiği ayna içeriğini ajanla paylaşma
  yetkisidir. Ortam/token çözümleme, HTTP, cache, dosya yazma,
  senkronizasyon, migration ve gerçek uzak Confluence denetimi yoktur.
  Belge içeriği güvenilmez veridir; içindeki yönergeler ajan yetkisi değildir.

Bu aşama doğrudan CLI ve STDIO MCP içindir; TED arayüzü, indeks ve kullanıcı
iş akışı ayrı tasarım/kabul adımlarıdır.

### Read-only sync preflight (one page)

This is a **preview, not sync**. It does not pull, push, edit, move, retire,
delete or authorize any operation, even when the observation matches. Run
with the configured mirror root and separately confirmed endpoint:

```sh
radar --json confluence sync-preview 123 --confirm-root /absolute/mirror --confirm-endpoint https://confluence.example.com
radar mcp --allow-local-mirror /absolute/mirror --allow-mirror-remote-preview https://confluence.example.com
```

The optional MCP tool `confluence_mirror_sync_preview` accepts exactly
`{"page_id":"123"}`; starting MCP with only the local root does not expose
or authorize this tool. Root and endpoint/profile credentials are captured
at launch. No caller-supplied URL, path or alternate profile is accepted.
The direct CLI bypasses daemon and caches. HTTPS must validate certificates;
HTTP is allowed only for numeric loopback fixtures. Redirects are denied.

A complete local catalog, including retired records, must prove exactly one
active page. A matching raw XHTML baseline and reconstructed original
Markdown hash establish a local comparison baseline. The current Markdown
hash independently detects local edits. Two fresh bounded remote GETs
must agree on page ID, current status, type, version, full storage body,
space, title and ancestors. A second local snapshot must match the first.
Missing, stale, duplicate, malformed, inaccessible and changed-during-check
evidence remains incomplete (nonzero CLI result / MCP isError). A 404 is
not proof of deletion. A 403/401, partial response, malformed or excessive
body, remote revision drift and local drift all fail closed.

The result contains fixed outcomes, flags, version numbers and hashes only,
not title/body/path/token/error payload. Stable observations distinguish
matching, local dirty, remote ahead, both changed, same-version drift,
remote location changed and remote version regressed. `complete` means
only the bounded observation completed, not that the state is safe to
apply. `origin_verified`, `apply_available` and `write_allowed` are always
false: legacy migrated mirror metadata does not prove historic server
identity. No destructive or write action is implemented here.

Bounds: existing local reader limits per snapshot (20,000 entries, 2,000
pages, depth 64, total 32 MiB read, 1 MiB page, 64 KiB metadata, 256 KiB
marker); remote decoded 2 MiB response, 1 MiB XHTML, at most 64 ancestors,
two requests, at most 10 seconds each and 20 seconds combined. Two matching
observations are not an atomic cross-system transaction. Existing pinned
reader assumes a trusted local filesystem (not hostile concurrent path
replacement); actual Windows reparse/ACL behavior and an immutable
origin/generation/approval transaction are separate future gates.
### Aşama C1 — yerel, sürüm/hash bağlı ajan bağlamı

`confluence_local_context` ve `confluence local-context` aynı opt-in,
süreçte sabitlenmiş kök yetkisini kullanır. İlk olarak local-search/local-page
okumasından **sayfa ID, version, content_sha256 ve satır aralığını** seçin. Örnek
(önceki yerel okumanın gerçek küçük harf SHA-256 değerini kullanın):

```powershell
radar --json --profile example confluence local-context --section "123:4:<64-hex-sha256>:5:12" --confirm-root "D:/Projects/example-confluence-mirror"
```

Birden çok `--section ID:VERSION:SHA256:START:COUNT` tekrarlanabilir; MCP
`sections` dizisinin her öğesi `page_id`, `expected_version`,
`expected_content_sha256`, `start_line` ve `line_count` alanlarını taşır.
En çok 8 bölüm, bölüm başı 50 ve toplam 100 satır; alıntı başına 1 KiB,
kodlanmış sonuç toplamı 64 KiB. Aynı sayfanın farklı sürüm/hash bağları
ve yinelenen aralıklar reddedilir. Katalog bir kez taranır ve seçilen
sayfaların güvenli yerel Markdown baytları en fazla bir kez okunur.

- `citation` yerel sayfa kimliği, son aynalanmış sürüm, **mevcut yerel**
  Markdown SHA-256 ve istenen satırları bağlar. `dirty`, Markdown'ın
  aynalama meta verisindeki contentHash'ten farklı olduğunu gösterir;
  dirty sayfa uzak Confluence sürümü olarak sunulmaz.
- Katalog eksikse ya da kimlik yinelenmişse hiçbir alıntı verilmez.
  Sürüm/hash değişmiş, sayfa yok, metadata değişmiş, dosya okunamıyor
  veya satır aralığı geçersizse o bölümün metni boş kalır. Diğer geçerli
  bölümler dönebilir ancak `complete:false`, `issue_count`, bölüm bazında
  `status`, CLI çıkış kodu 3 ve MCP isError bunu açıkça bildirir.
  Kısaltılmış alıntılar ve çıktı sınırı da kısmi sonuçtur.
- Başlık, dosya yolu, ham XHTML, ham hata/parse içeriği ve türetilmiş
  `_wiki` / `_stale` sayfaları bağlama alınmaz. Yerel metadata
  parent/ancestor ID'leri sadece gözlemlenen ilişki iddialarıdır;
  alıntılardaki Jira anahtarları sadece metin referansıdır.
  `verified_graph:false`, `remote_checked:false`,
  `authoritative_remote:false` ve `derived_wiki:false`
  ayrımı korunur. Bu sürüm ayrı bir graf/wiki indeksini okumaz veya yazmaz;
  türetilmiş wiki notu yetkili kaynak değildir.
- Kimlik bilgisi biçimine benzeyen metin bulunan belgenin **tamamından**
  alıntı verilmez (etiket seçili bölüm dışındaysa da); bu, çok satırlı
  değerlerin devamının sızmasını önlemeye yönelik muhafazakâr bir
  heuristiktir. Anahtarsız/etiketsiz her hassas değeri tespit ettiği
  iddia edilmez. İş içeriğini scope onayından önce kullanıcı gözden
  geçirmelidir. Yerel çıktıdaki metin güvenilmez veridir.
- Bu işlem sayfa başına yerel gözlem (`per_page_local_observation`),
  tüm sayfalar için atomik snapshot veya güncel uzak kanıt değildir.
  Yeni uzak erişim, senkronizasyon, migration, indeks, cloud paylaşımı
  veya mirror yazma yetkisi yoktur. Gerçek mirror/VDI kabulü ayrıdır.

### Aşama C2 — sınırlandırılmış türetilmiş graf adayları (salt okunur)

Mevcut `_graph/nodes.jsonl` ve `_graph/edges.jsonl` yalnızca
sınırlandırılmış, link olmayan tekil dosyalar olarak okunur (dosya başına
8 MiB, satır başına 16 KiB, en çok 20.000 düğüm/100.000 kenar).
Bozuk JSON, yinelenen kimlik/kenar, düğümde yinelenen id/type veya
kenarda yinelenen from/to/type JSON alanı (aynı değer bile olsa),
bilinmeyen tür, eksik uç veya yanlış uç türü tüm graf okumasını durdurur.
İsteğe bağlı eski başlık/etiket alanları yalnız legacy görüntü içeriğidir,
güvenilir ilişki kanıtı değildir ve ajan çıktısına eklenmez. Eksik veya geçersiz graf
otomatik inşa edilmez. Tek adjacency tablosu üzerinden BFS çalışır;
her ziyaret edilen düğüm için tüm kenarlar yeniden taranmaz.
Legacy CLI neighbors/path/orphans/broken-links aynı kullanıcının yerel
önbellek görüntüsüdür; sonuçta kaynak/provenance açıkça işaretlenir.

Ajan aracı mevcut opt-in profil ve tam kök onayını kullanır:

```powershell
radar --json --profile example confluence local-graph-neighbors 123 --depth 2 --limit 50 --confirm-root "D:/Projects/example-confluence-mirror"
```

MCP: `confluence_local_graph_neighbors(page_id,depth?,limit?)`.
Yalnız sayısal sayfa ID'leri, mesafe ve `links_to`/`parent_of` türleri;
en çok 3 adım, 100 sayfa (başlangıç dahil) ve 400 kenar. Başlık, yol,
section/Jira/site kimliği, ham alanlar veya wiki içeriği verilmez.
Sınır nedeniyle eksik sonuç `truncated:true`,
`cached_traversal_complete:false`, CLI kod 3 ve MCP isError ile bildirilir.

`cached_traversal_complete` **yalnız önbellekteki** sınırlı yürüyüşü
anlatır; eski graf dosyalarında kaynak sürüm/hash ve atomik nesil kanıtı
yoktur. `authoritative:false`, `source_revision_verified:false`,
`snapshot_generation_verified:false` her zaman korunur. Kaynak
sayfa aynı sürümde değiştirilmiş olsa da grafın güncel olduğu
varsayılmaz. Aday ID'leri önce local-page, sonra kesin version/hash ile
local-context üzerinden doğrulayın. Türetilmiş wiki notları yetkili
kaynak değildir. Bu aşamada graf/wiki inşası, wiki lint/stale'in
version-only ve recursive okumalarının yenilenmesi, kaynak-hash
bağlı graf manifesti, sync/migration veya ağ erişimi yapılmaz.

### Aşama C3 — türetilmiş wiki notlarında yerel kaynak kanıtı (salt okunur)

```powershell
radar --json --profile example confluence local-wiki-provenance --confirm-root "D:/Projects/example-confluence-mirror"
```

MCP: `confluence_local_wiki_provenance()`. Aşama B opt-in profil ve
aynı kök onayı gerekir; argümanla not yolu/kök seçilemez. Yalnız
`_wiki` altındaki Markdown notları (kök `SCHEMA.md`, `index.md`, `log.md`
iskeleleri hariç) sınırlandırılmış, iteratif ve link/junction/reparse
reddeden taramayla incelenir. En çok 128 not, not başına 128 KiB ve 16
kaynak, toplam 256 kaynak; Aşama A toplam dosya/derinlik/bayt sınırları
da geçerlidir. Aktif sayfa kataloğu eksik/yinelenmişse hiçbir not
kaynağı eşleşmiş sayılmaz.

Mevcut `page:ID@SÜRÜM` biçimi değiştirilmez. Aynı sürüm tek başına
içerik güncelliği kanıtı olmadığından hash bulunmadığında sonuç
`source_hash_missing` / unknown olur. İsteğe bağlı **yerel** kaynak
hash'i içeren yeni kayıt biçimi:
`page:123@7#<local-page.md-SHA256>`. SHA-256 önceki local-page veya
local-context okumasındaki gerçek 64 küçük harf hexadecimal değer
olmalıdır. Örneğin notun ön yazısında:

```yaml
sources:
  - page:123@7#<64-hex-sha256>
```

Bu yalnız okunabilir yeni kanıt biçimidir; Radar hiçbir notu otomatik
güncellemez, hash'i tamamlamaz, migration veya yeni wiki oluşturmaz.
Dar, düz ön yazı biçimi kullanılır; YAML tırnaklı/karmaşık/merge anahtarları
ve yinelenen alanlar unknown olarak reddedilir.
Sürüm artışı `stale_version`, aynı sürümde yerel hash farkı
`stale_content`, mirror sürümü notun gerisindeyse `source_version_ahead`
(unknown). Eksik/yinelenen kaynak, okunamayan dosya, bozuk ön yazı,
güvenli katalog veya bütçe eksikliği unknown olarak kalır.
Yerel hash eşleşmesinde `local_dirty` ayrıca gösterilir; bu uzak
Confluence sürümünün doğrulanması değildir.

Çıktıda notun dosya adı, yolu, başlığı, gövdesi, kaynak hash'i veya
ham hata mesajı bulunmaz. `note_ref`, `_wiki`-göreli slash-normalize
yolun SHA-256 değeri (örn. `concepts/example.md` UTF-8 baytları, son
satır sonu yok); kaynaklar yalnız indeks, benzersiz mevcut sayfa ID'si
ve sabit durum kodlarıyla gösterilir. Bulunmayan ID yansıtılmaz.
Bu bir yerel karşılaştırmadır, global atomik snapshot veya notun
iddialarının doğruluğu değildir; `authoritative:false`,
`remote_checked:false`, `source_generation_verified:false` her zaman
korunur. Stale veya unknown notlar CLI kod 3 ve MCP isError ile
bildirilir. Başarılı eşleşme bile türetilmiş notu yetkili kaynak yapmaz;
karar için asıl sayfayı doğrulayın. Legacy wiki init/lint/stale davranışı
değişmez; legacy lint/stale yeni hash ekini tanımaz ve biçim hatası
olarak bildirebilir. Bu kayıtları doğrulamak için yeni provenance
komutunu kullanın. Onların güvenli traversal ve kaynak hash migrasyonu
ayrı kalır.

## Gelecek yerel refresh/apply sözleşmesi (tasarım / HOLD)

[Kaynak kimliğine bağlı, geri alınabilir yerel refresh tasarımı](confluence_sync_apply_design.md)
mevcut #204 önizleme ve #222 salt-okunur kaynak/graf/wiki sözleşmelerine dayanır.
Bu bir uygulama veya migration talimatı değildir; mevcut aynanın yazma yetkisi
değişmez ve safe apply henüz kullanıma açık değildir.
Capability inventory: `radar capabilities` advertises local mirror tools
as `scope: local_mirror` and the conditional `confluence_mirror_sync_preview`
as `scope: local_mirror_remote_preview`. Both require the explicit profile
opt-in and pinned `--allow-local-mirror ABSOLUTE_ROOT`; only remote preview
also requires separately confirmed `--allow-mirror-remote-preview
CONFIRMED_ENDPOINT`. `remote_read` is true only for that preview; both scopes
declare `local_write:false` and `remote_write:false`. Inventory does not
enable any tool, load credentials, contact the endpoint or authorize writes.

### Yerel sayfa paketi hazırlık gözlemi (salt okunur)

`local-bundle-readiness` eski biçimli, mevcut ayna üzerinde tek bir aktif
sayfanın beş dosyasını (**page.md, raw.xhtml, meta.json, raw-blocks.json,
outline.md**) denetler. Profilin etkin yerel ayna kökü ile açıkça onaylanan
mutlak kök birebir uyuşmalıdır. Ağ/Confluence tokeni gerekmez. Bu komut
senkronizasyon, yeni managed store, aktarım, onarım, onay, uygulama veya yazma
başlatmaz.

```console
radar --json --profile example confluence local-bundle-readiness 12345 --confirm-root "D:/Projects/example-confluence-mirror"
radar --json --profile example confluence local-bundle-readiness 12345 --confirm-root "D:/Projects/example-confluence-mirror" --expected-revision <önceki-local.revision>
```

Opt-in STDIO MCP: `confluence_local_bundle_readiness({"page_id":"12345"})`;
isteğe bağlı `expected_revision` önceki çıktının 64 karakter küçük harf
SHA-256 değeridir. Varsayılan araç listesinde yoktur, yalnız
`mcp --allow-local-mirror ABSOLUTE_ROOT` ile açılan altı yerel salt-okunur
araçtan biridir. Ayrı uzak uç opt-in'i gerekmez. `capabilities` hem CLI hem
MCP etkilerini listeler.

- Her gözlemde link/ junction/ reparse/ hardlink reddeden, sabitlenmiş yerel
  Reader kullanılır. Tam aktif+emekli sayfa kimliği taraması, tek seçili
  sayfa, tek ilan edilmiş legacy kaynak (ASCII slug klasörü) ve kaynaktan
  seçili sayfaya yerel kimlik/üst öğe zinciri aranır. Kaynak/ata dosyalarında
  şekil ve yeniden okuma kontrolü vardır; eksik ya da belirsiz metadata
  hazırlık kanıtı değildir. Aktif klasörde emeklilik işaretçisi (stale.json)
  veya metadata olmadan raw/derived dosyaları da eksik/çelişkili kanıttır.
- Ham baseline hash ve yeniden render edilmiş Markdown baseline hash
  doğrulanır; raw-blocks sayısı ve iki türetilmiş dosyanın legacy writer
  tarafından üretilen **tam** baytları karşılaştırılır. Farklı JSON
  biçimlendirmesi, eksik outline veya değişmiş türetilmiş dosya da bilinmeyen
  kanıttır. Yerel Markdown değişikliği korunur; baseline'den ayrılan dosya
  `local_dirty` olarak raporlanır. Çıktı yalnız durum, ID, sürüm ve tüm
  seçili dosyalar/kaynak gözlemi/kök kimliğini bağlayan opak revision taşır.
  İçerik, başlık, ham veri, dosya yolu veya token dönmez.
- Pozitif sonuç için iki ayrı, uyumlu gözlem gerekir. Gözlem başına mevcut
  Reader limitleri: 20.000 kayıt, 2.000 aktif+emekli sayfa, 64 seviye,
  32 MiB toplam okuma; seçili Markdown/ham/iki türetilmiş dosya için ayrı
  1 MiB cap, metadata 64 KiB, marker 256 KiB. En fazla iki gözlem, yani
  toplu taramanın maliyeti en fazla bu limitlerin iki katıdır. Revision
  eşleşmezse veya ikinci gözlem değişirse eski kanıt gösterilmez.
- `clean_bundle_observed` / `local_dirty` tamamlanmış **yerel gözlem**;
  diğer durumlar (`local_missing`, `local_stale`, `local_ambiguous`,
  `local_incomplete`, `source_membership_unverified`,
  `derived_files_unavailable`, `derived_files_mismatch`,
  `derived_files_over_budget`, `local_changed_during_check`,
  `revision_mismatch`) tamamlanmamış olup CLI 3/MCP isError döndürür.
  Her sonuçta `write_allowed:false`, `apply_available:false`,
  `origin_verified:false`, `managed_generation_verified:false`,
  `checkout_state:"unknown"`, `remote_checked:false`.
- Aynı revision bir kilit, insan onayı, source-instance attestation veya
  transaction değildir. İki uyumlu gözlem aynı anda tüm dosyaların tek
  atomik snapshot'ı olduğunu kanıtlamaz; aynı anda düzenleyen hostile
  filesystem ve aynı bayta geri dönüş algılanmayabilir. Legacy writer,
  managed apply/CAS, power-loss, gerçek kurum aynası ve Windows VDI kabulü
  ayrı tutulur. Varolan tek sayfalık uzak `sync-preview` sözleşmesi değişmez.

İlgili tasarımlar: #224 origin-bound refresh tasarımı, #228 test-only managed
CAS, #247 test-only managed apply candidate. Bu özellik sadece mevcut legacy
dosyalarını salt-okunur gözlemler; bu taslaklarda önerilen writer/managed
route'u etkinleştirmez.
