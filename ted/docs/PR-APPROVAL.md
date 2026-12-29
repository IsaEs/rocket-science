# PR manuel onay: aynı UI, CLI ve MCP kontratı

Eski yalnız `--yes` / `confirmed=true` onayı ve boş HTTP POST artık
kabul edilmez. Yeni Radar birlikte kurulmalıdır; eski Radar'a veya
`bb review-status` komutuna fallback yoktur.

```sh
ted pr approve-preview --config ted.toml DEMO coupon-svc 42
ted pr approve --config ted.toml DEMO coupon-svc 42 --expected TOKEN_FROM_PREVIEW --yes
```

MCP araçları `ted_pr_approve_preview` (project/repo/pr), `ted_pr_approve`
(aynı hedef + expected + confirmed=true); HTTP GET /approve-preview ve
POST /approve (expected, confirmed) da aynı kodu kullanır. Gösterilen
kimlik: proje/repo/PR numarası, kimliği doğrulanmış reviewer, kaynak ve
hedef branch ve tam commit, kontroller. `--yes` / confirmed çağıranın
insan onayı aldığına dair beyanıdır; insan varlığının kanıtı değildir.

Manuel review, build/conflict durumunu bir bilgi olarak gösterir ve
insanın bunları değerlendirip onaylamasını sağlar; otomatik onay
kuralları ise build/conflict kontrollerinde başarısız olduğunda göndermez.
Her iki yolda açık PR, tanımlı reviewer'ın gerçek Radar token sahibi
olması, reviewer üyeliği, kendi PR'ı olmaması, draft olmaması ve tam
kaynak/hedef kimliği şarttır. Radar göndermeden hemen önce tekrar okur.
Manuel onay, PR ekranında Review taslağı/yorum yayınlamadan ayrı bir
işlemdir; otomatik çalışma saatinden bağımsızdır. Eski Bitbucket yanıtında
reviewer `status` alanı yoksa ancak `approved` açık bir boolean ise,
doğrulanmış tekil reviewer'ın manuel onay durumu okunur. Eksik iki alan,
bilinmeyen/çelişkili durum, farklı token sahibi, stale/değişen commit veya
atanmamış reviewer durumunda gönderim yapılmaz; nedeni önizlemede gösterilir.
Otomatik onay için açık `status` zorunluluğu değişmez.

Bitbucket participant PUT işleminin kaynak/hedef commit koşullu atomik
precondition'ı olmadığı için son okuma ile PUT arasındaki uzak yarış
tamamen önlenemez. TED merge yapmaz.

`pr-gate.lock` aynı state_dir kullanan daemon, CLI, MCP ve otomatik
gate arasında tek süreçlerarası claim'dir; ağ işlemi boyunca tutulur,
diğer çağrılar beklemez, açıklayıcı busy hatası alır. Kalıcı
`pr-approval-receipts.json` PUT öncesi attempted kaydını atomik yazar;
yanıt kaybı, hatalı kimlikli cevap, işlem çökmesi veya receipt yazma
hatası belirsiz kalır ve aynı PR/canonical actor için yeni source dahil
tekrar gönderime izin verilmez. Yalnız Radar'ın exact typed
`dispatched=false` cevabı güvenilir pre-write reddidir. Başarı cevabı
authenticated participant/status ile eşleşmeli; aynı kaynak commit için
tekrar gönderim engellenir, hedef branch hareketi bu engeli kaldırmaz.
Kayıtlar budanmaz; 10.000 kayıt/8 MiB dolarsa yeni gönderim fail-closed.
Manuel “gitmedi” sıfırlama yoktur. Eski Radar hata metinlerinden kesin
başarısızlık çıkarılmaz; Bitbucket'ta kontrol edin.

`APPROVED` durumunu görmek TED'in onay gönderdiğini kanıtlamaz. Kaynak
commit kanıtı için participant `lastReviewedCommit` eşleşmesi gerekir;
eksikse bilinmeyen, eski otomatik kanıt ise tarihsel gösterilir. TED
yalnız kesin gönderim + eşleşen kaynak kanıtı ve gözlemlenen hedef
commit'ini birlikte kaydeder. Hedef commit, uzak PUT için atomik garanti
değil, preflight kanıtıdır. Yeni ledger yalnız bu sürümden sonraki
gönderimleri kapsar; eski otomatik aynı commit başarı kayıtlarından
otomatik tekrar yapılmaz.

Otomatik gate için build durumu bütün sayfaları okunmadan onay
gönderilmez. Radar exact modunda 20 sayfa / 2.000 kayıt sınırı, doğrulanmış
`start/size/limit/isLastPage/nextPageStart`, tekil build anahtarları ve
bilinen durumlar gerekir. Hatalı, eksik, tekrarlı, ilerlemeyen veya eski
sayfa kesin başarısız ön kontrol sayılır. İnsan onayında bu durum bir
bilgi/uyarıdır, otomatik build kapısını değiştirmez.

Yorum/diff koşulu olan otomatik kurallar yalnız tam ve güncel kanıtla
çalışır. `radar bb pr-comments --complete` tam sayfalama ister; eksik
veya belirsiz yorum geçmişi, edit/delete, yanlış revizyon veya kesik/binary
diff otomatik gönderimi durdurur. Yorum kanıtı kaynak ve bilinen hedef
rescope sonrasındaki temiz ADDED aktivitelerden gelir. Radar ön kontrolü
sonrasında aynı PR kimliği, kaynak/hedef ve koşul kanıtı yeniden okunup
aynı kural/karar kontrol edilir. Kanıt değiştiyse onay gönderilmez.
Uzak sistemde kontrol ile koşulsuz PUT arasındaki son yarış tamamen
ortadan kalkmaz; insan onayı yolu değişmez.

Otomatik onayda eksiksiz build listesi boş olamaz: en az bir
`SUCCESSFUL` ve tüm build'ler başarılı olmalıdır. Bu, eski boş-listede
uyarı davranışından bilinçli bir otomatik fail-closed değişikliktir;
insan onayı aynı eksik build bilgisini görür ve elle karar verebilir.
Radar otomatik gönderimden hemen önce merge ve tam build kanıtını
tekrar okur; kanıt değişirse / başarısızsa / bilinmiyorsa son PUT yoktur.
Ardından kesin PR kimliğini son kez okur. Radar'ın PUT çağrısından **önce**
kanıtladığı okuma hatası (ör. final PR GET 503) kimliğe bağlı
`dispatched=false` olarak döner: yeni açık onay/önizleme ile tekrar
mümkündür. İşlem çıkışı, yanıt kaybı, PUT hatası veya anlaşılmaz yazma
yanıtı bu sınıfa girmez ve kalıcı belirsizlik korunur.
