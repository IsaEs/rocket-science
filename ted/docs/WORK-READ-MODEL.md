# Yerel iş durum modeli, V1
`ted work --config ted.toml read-model DEMO-123`, MCP
`ted_workspace_read_model({"key":"DEMO-123"})` veya doğrulanmış
`POST /api/workspace {"action":"read_model","key":"DEMO-123"}` aynı Rust
projeksiyonunu çağırır. Genel typed CLI yolu da
`ted workspace --config ted.toml --request request.json` ile aynı action'ı kabul eder.

Bu ilk dilim **yalnızca mevcut `work.json` dosyasını ve TED'in yapılandırılmış
kimlik eşlemelerini** okur. İkinci kayıt veya önbellek oluşturmaz; Git, Jira,
Radar, Jenkins, agent süreci veya deploy çağrısı yoktur. Bir kaydın varlığı,
onayın geçerli bir kayıtta görünmesi, paket/branch bağının mevcut olması ve
gerçekte deploy/test edilmiş olması farklı şeylerdir.

- `source.state`: recorded, missing, unavailable, invalid, changed, oversized.
  `data:null` kaynağın okunamadığını gösterir, sıfır paket/oturum anlamına gelmez.
  `source.record_sha256` gözlenen dosyanın tam SHA256'sıdır, Git SHA değildir.
  `observed_at` bu okumanın zamanıdır; remote veri zamanı değildir. Eşlemeler
  çalışmakta olan TED'in yüklediği config'den gelir; diskteki son config
  revizyonunu gözlemlediği iddiası yoktur.
- `analysis.state`: current_recorded, stale, unapproved, ambiguous, invalid,
  incomplete, missing; revision ve digest mevcut kayıtla bağlıdır, onay
  üretmez; aynı revizyon için onay zamanı taslak güncellemesinden eskiyse
  invalid kalır. `binding_review_required`, mevcut Work bağ kontrolü ve
  daha sıkı yerel kimlik kontrolünün birleşimidir.
- Paket kimliği: exact yerel pN kayıt id'si, configured service/repo eşlemesi
  (alias/default yok), başında sıfır olmayan kanonik Jira numarasıyla aynı
  projede farklı child, child anahtarını içeren geçerli branch (offline Git
  ref biçimi; nokta/lock bileşenleri reddedilir). Kanonik olmayan kardeş kayıt
  varsa bağ review gerektirir; alias normalizasyonu yok. Çelişkili veya eksik kimlik açıkça belirtilir.
  Sadece yerel kayıt durumu; done bile başarılı build veya deploy demek değildir.
  PR için yalnızca configured Bitbucket base ve repository'ye uyan yerel adresin
  project/repo/number kısmı çıkartılır; SHA'lar null, review unknown. Ham URL yok.
- Session: yerel sN, tanınan sağlayıcı, stage, varsa geçerli paket referansı.
  UUID yalnızca iç doğrulamada kullanılır; dış UUID, cwd, checkpoint, transcript,
  note veya prompt yoktur. Bitiş/son gözlem başlangıçtan önce veya son gözlem
  bitişten sonra ise record state unknown. Açık kayıt aktif süreç/lease kanıtı değildir.
- Sınırlar: tek work.json en çok 4 MiB, 128 paket/128 session. Fazla kayıt varsa
  o koleksiyonda satırlar atlanır, observed count ve oversized kapsamı belirtilir;
  kesilmiş koleksiyonda tekil kimlik iddia edilmez. Satır ordinali yalnızca
  o kayıt anı için teşhis değeridir.
- Jira, Git/worktree, PR review, build, deploy commit, health, test, agent ownership
  dış eksenleri ayrı ve unknown kalır; hiçbir yeşil toplam sonuç veya izin yoktur.

Mevcut UI'nin diğer veri kaynaklarının bu modele taşınması, gerçek remote
kanıtların exact SHA ile birleşmesi ve Günüm karar kuyruğu ayrı sonraki aşamadır.
Gerçek CLI/STDIO MCP/auth HTTP ve olumsuz fixture kanıtı:
`cargo test --locked --test work_read_model_parity`.
