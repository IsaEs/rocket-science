# Doğrudan seçili PR yorumlarını yayınlama

UI, CLI ve MCP aynı preview ve apply servisinden geçer. Eski yalnız
`indexes` + `--yes` / `confirmed=true` yayınlama yolu artık kabul edilmez.
Yalnız seçili yorumlar, kullanıcı exact preview'u gördükten sonra gönderilir:

```powershell
ted pr publish-preview --config ted.toml DEMO coupon-svc 42 --indexes 0,2
# Yukarıdaki exact gövde/anchor, kaynak ve hedef SHA'yı incele ve açık onay al.
ted pr publish --config ted.toml DEMO coupon-svc 42 --indexes 0,2 --expected TOKEN_FROM_PREVIEW --yes
```

MCP: `ted_pr_publish_preview(project, repo, pr, indexes)` ve
`ted_pr_publish(project, repo, pr, indexes, expected, confirmed)`.
HTTP: `POST /api/prs/{project}/{repo}/{id}/drafts/publish-preview` gövdesi
`{"indexes":[0,2]}`; `/drafts/publish` gövdesi
`{"indexes":[0,2],"expected":"...","confirmed":true}`.

Preview'da **tam kaynak ve hedef commit**, PR kimliği, seçilen gerçek yorum
gövdesi (severity prefix dahil) ve efektif anchor görünür. Diff'te satır/dosya
bulunmuyorsa yorumun gerçek genel PR konumu preview'da gösterilir.
Hash tüm sıralı yerel taslak setini (yayınlanmış satırlar dahil) ve canonical
seçimi, gerçek payload ve iki commit'i kapsar. Apply, kilit altında fresh
preview'u tekrar hesaplar; herhangi bir farkta dış yazı yok. Remote revizyon
her yorumdan önce yeniden kontrol edilir. Bitbucket yorum endpoint'i atomik
conditional head yazmayı desteklemediğinden son kontrol ile yazı arasındaki
uzak yarış tamamen önlenemez. `--yes` / `confirmed` çağıranın beyanıdır;
gerçek insan onayını kriptografik olarak kanıtlamaz.

## Dış yazım ve kurtarma

Workflow Onaylar ve doğrudan publish aynı proje/repo/PR draft kilidini ve
ortak kalıcı publication ledger'ı kullanır. Direkt preview/apply, #88
approval claim → draft claim sırasını korur ve remote işlem sırasında
approval claim tutmaz. Her yorumdan önce hem original draft kimliği hem
efektif uzak payload kimliği `attempted` olarak atomik saklanır. Başarılı
remote cevap sonrası published flag, ortak `confirmed` receipt ve varsa
#88 approval receipt sırasıyla kalıcı yazılır. Aynı kaynak revizyonundaki
aynı yorum (index değişse veya farklı dosyalar PR geneline düşse bile) tekrar
gönderilmez. Response kaybında attempted durable kalır; kalan yorumlar
durdurulur, önceden doğrulanmış yorumlar tekrar gönderilmez. Ledger'ın yerel attempted
kaydı başarısız olur ve remote post henüz çağrılmamışsa yalnız bu yorumun
onay kartındaki in-flight işareti temizlenebilir. Önceden doğrulanmış
receipt'ler ve seal değişmez. Marker kaydı da başarısız olursa/kaza olursa
belirsiz durum korunur; ledger'a yazılmış olabilecek attempted kayıt
silinmez ve sonraki deneme engellenebilir. Radar stderr/exit code (4xx
dahil) kesin "yazı olmadı" kanıtı değildir; manuel not-sent reset yoktur.
Ledger'dan önce yayınlandığı
bilinen draft flag'leri de aynı-head düzenlemelerde korunur ve duplicate
yayını engeller.

Ledger `<state_dir>/reviews/` içinde mevcut PR draft dosyasıyla aynı isim
kökünde `*.publication.json` biçiminde bulunur. En
fazla 10.000 hash kaydı (yorum başına 2 kimlik) saklanır; dolu/bozuk kayıt
hata verir, geçmiş sessizce silinmez. Sembolik bağlantı veya bozuk draft
dosyası gönderim için kabul edilmez. Okunamayan bir approval kaydının hangi
PR'a veya belirsiz yazıya ait olduğu doğrulanamayacağından direct preview
ve yayın fail-closed olur; bozuk kaydı sessizce atlama yoktur. Eski ledger öncesi belirsiz workflow
approval aynı PR/head için direct publish'i engeller; uzak sistemde
mutabakat yapın. Yeni ledger kapsamındaki belirsiz kart, uzak sistemde
kontrol edilip açıkça reddedildikten sonra farklı bir yorum için preview
hazırlanabilir; belirsiz/confirmed yorumun aynısı yine engellenir.
İki farklı sürümdeki daemon/CLI'yi aynı state_dir üzerinde paralel çalıştırmayın.

Bu PR **direct PR approval** veya merge davranışını değiştirmez. Bunlar
ayrı parity kapsamıdır. Operasyon sözleşmesi:
[pr-publication.json](contracts/pr-publication.json).
