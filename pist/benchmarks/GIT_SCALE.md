# Git scale harness (report-only)

`git_scale.py` ölçer: sentetik repolarda Pist'in for-each-ref çağrısı, seri/paralel, iptal, süreç-soğuk/sıcak, isteğe bağlı `pist worktree`. Kullanım: `python git_scale.py --temp-root <geçici> [--pist pist.exe]`. Hosted koşu: .github/workflows/pist-git-scale.yml.

## Kısıtlar ve uyarılar (Lülülü incelemesi sonrası eklendi)
- Her modda yalnızca 3 tekrar var ve sıra sabit (seri, 4 işçi, sınırsız); sıra etkisi ve önbellek ısınması ayrıştırılmadı.
- Seri/paralel karşılaştırmasında hata sayısı yalnız son tekrardan geliyor.
- Süreç sayıları sistem genelinde sayılır (adı `git` ile başlayan her süreç); Windows'ta başlatıcı + gerçek git 2 sayılır.
- Çocuk bellek tepeleri toplanmıştır (üst sınır); eşzamanlı tek bir süreç ağacı tepesi değildir.
- Örneklenen özel bellek yaklaşıktır; kısa ömürlü süreçler kaçabilir. CPU yalnız alt sınırdır.
- VDI'daki tam Git sürümü (2.54.0) ve commit limiti burada yeniden üretilmedi (hosted: Git 2.56.1, ~16 GB boş commit).
- A/B regresyonu kanıtlanmadı; arayüzde odak değişiminde gerçek iptal de kanıtlanmadı.
- Olumsuz sonuç ("OOM oluşmadı") yalnız bu sentetik fixture için geçerlidir (tek commit, 20 karakterlik ASCII ref adları).
