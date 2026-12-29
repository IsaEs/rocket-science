# Windows TED ilk açılış flaşı — ek EXE olmadan deney (#169)

**Durum: yalnız ölçüm taslağı.** Ürün, yükleyici, kısayol, otomatik güncelleme
ve CI davranışı değişmez. İkinci bir TED executable dağıtılmaz. Kurumsal
VDI'da test etmeyin; izole, internete kapalı, atılabilir bir Windows VM ve
boş kullanıcı profili kullanın.

## Karar ve gerekçe

* TED hâlihazırda console-subsystem binary'sidir. Explorer'dan doğrudan
  başlatılınca Windows konsolu Rust'ın `main()` fonksiyonundan **önce**
  açabilir. `desktop::detach_own_console()` yalnız TED'e ait konsolu
  gizler/ayırır; paylaşılan çağıran terminali gizlemez. #168, son kalan
  *child* console programlarını ayrı başlatır; ilk OS penceresini çözmez.
* Claude'un tek Windows 11 build 26300 gözlemi: normal TED'de ~0,2 saniye
  ilk konsol görünümü, `conhost.exe --headless` ile iki ShellExecute
  başlatmasında sıfır pencere. Bu gerçek Explorer çift tıklaması,
  Win10, güncelleme ve hata durumlarının kanıtı değil.
* `conhost --headless` belgelenmiş bir ürün API'si değil. Microsoft Terminal
  bakımcıları [#13914](https://github.com/microsoft/terminal/issues/13914)
  ve [#2010](https://github.com/microsoft/terminal/issues/2010) içinde
  doğrudan CLI'nin desteklenen yüzey olmadığını; [#17178](https://github.com/microsoft/terminal/issues/17178)
  içinde wrapper exit code'unun child exit code olmadığını açıklıyor.
  Bu nedenle yalnız kontrollü karşılaştırma, ürün varsayılanı değil.
* **İlk tercih: belgelenmiş direkt Shell Link minimizasyonunu ölç.**
  [IShellLink SetShowCmd](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllinka-setshowcmd)
  `SW_SHOWMINNOACTIVE` (7) tanımlar. Ek program/EXE yok; kısayol doğrudan
  aynı `ted.exe` yoluna işaret eder. Ancak bu **sıfır flaş garantisi
  vermez**: taskbar ikonu göz kırpabilir; Windows
  [ShowWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindow)
  ve [STARTUPINFO](https://learn.microsoft.com/en-us/windows/win32/procthread/setting-window-properties-using-startupinfo)
  davranışı yüzünden TED penceresi de minimize olabilir. Bunlardan biri
  görülürse çözüm kabul edilmez.
* Belgelenmiş `CREATE_NO_WINDOW` ile bir üst süreç mevcut console binary'yi
  konsol penceresiz başlatabilir ([Microsoft Process Creation Flags](https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags)).
  Bu deneyin pozitif kontrolü, **Explorer kısayolunun aynı creation flag'i
  geçebildiği anlamına gelmez**. PowerShell'i hidden başlatmak ayrıca
  kendi ilk konsol flaşına yol açabilir. WScript/VBScript, HTA, scheduled
  task veya güvenlik politikası istisnası eklemiyoruz.
* Alternatif tek binary'yi GUI subsystem'e çevirmek ve CLI için
  `AttachConsole(ATTACH_PARENT_PROCESS)` çağırmaktır. Subsystem seçimi
  PE başlığındadır ve süreç başlatılırken, argümanlar Rust'ta
  ayrıştırılmadan önce uygulanır. Shell'in bekleme davranışını sonradan
  `AttachConsole` düzeltemez. Microsoft
  [GUI/console dual-mode açıklaması](https://devblogs.microsoft.com/oldnewthing/20090101-00/?p=19643%2F),
  [cmd start](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/start),
  [PowerShell process davranışı](https://devblogs.microsoft.com/powershell/managing-processes-in-powershell/)
  ve [GetStdHandle](https://learn.microsoft.com/en-us/windows/console/getstdhandle)
  farklı bekleme/STDIO kurallarını açıklar. GUI uygulamalarında standart
  handle'lar yok/invalid olabilir; pipe redirection varsa bunları
  console handle ile ezmemek gerekir. Etkileşimli cmd/pwsh prompt'un
  uygulama bitmeden dönmesi, karışan input/output, exit code sırası,
  pipeline ve MCP STDIO bozulması bu yaklaşım için **ürün engeli**.
  Varsayılan GUI subsystem'e geçmiyoruz. `start /wait`,
  `Start-Process -Wait` veya bir script wrapper şartı da mevcut CLI
  arayüzünün geriye uyumluluğu değildir.

Özet: direkt minimize kısayol gerçek Explorer + Windows sürümleri + normal
CLI testlerinde kabul edilirse, ancak açık opt-in olarak değerlendirilebilir.
Başarısızsa açık ilk terminal flaşını kabul etmek veya desteklenen native
GUI launcher gibi dördüncü EXE'yi kullanıcının onayıyla yeniden tasarlamak
kalır (#169 mevcut hali alınmaz). Tek EXE ile çıplak çift tıklamada
garantili sıfır flaş ve bugünkü console CLI semantiğini birden vaat etmiyoruz.

## 1. Hazırlama (çalıştırmaz, yüklemez)

Windows PowerShell 5.1 veya 7; Python 3.9+ sadece STDIO testi için.
TED'i exact commit'ten normal Windows release biçiminde derleyin, SHA-256'yı
belgeleyin. Kaynak commit/build provenance bağımsız doğrulanmalı:
script `-Commit` değerini iddia olarak kaydeder, binary'nin SHA'sını
doğrular; binary'yi commit'e bağlayan imza üretmez.

```powershell
# Disposable offline VM, bu repo checkout'unda:
$exe = 'C:\isolated-build\ted.exe'
# Bu değer doğrulanmış build artifact'inin önceden kaydedilmiş SHA-256'sı.
$sha = '<64 hexadecimal SHA-256>'
$commit = '<40 hexadecimal exact commit>'
.\prepare-shortcuts.ps1 -Exe $exe -ExpectedSha256 $sha -Commit $commit -DisposableOfflineTestVM
```

Her seferinde yeni TEMP dizini, dört ayrı sentetik profil/localhost portu,
stabil `ted.exe` kopyası, gerçek Radar'a veya PATH'e gitmeyen
**var olmayan mutlak fixture yolu**, deploy/PR/worklog
yazma/update kapalı konfigürasyon üretir. Mevcut Desktop, Start Menu,
uygulama dizini/shortcut'lar veya registry değiştirilmez; executable
başlatılmaz. Hedef, argümanlar, working directory, WindowStyle kısayolun
kendisi yeniden okunarak doğrulanır. TEMP yolu Unicode ve boşluk içerir.
`setup.json` sonuç dizinini ve SHA/konfigürasyon hash'ini gösterir.
Portlar test başında geçici seçilir; test sırasında çakışma
görülürse yeni fixture hazırlayın, portu elle başka aktif uygulamaya
yönlendirmeyin.

## 2. Gerçek Explorer çift tıklama

Her Windows 10 hedef sürümü (kullanımda ise), Windows 11 hedef sürümü
ve kullanılan default terminal (Console Host / Windows Terminal) için:
normal kullanıcı hesabı, aynı makine, aynı binary, sentetik VM. OS
build, terminal profili, WebView2, Defender durumu (değiştirmeden) rapora
yazılır. Şirket ekranı, terminal içeriği veya kişisel ayar kaydedilmez.

* 60fps veya daha iyi temiz VM masaüstü kaydı, gözle değerlendirme ve
  aşağıdaki WinEvent event hook gözlemi beraber kullanılır. Hook yalnız
  bilinen konsol sınıflarını kaydeder (pencere başlığı/içeriği değil).
  Callback gecikebilir, tanınmayan host sınıfları olabilir; **sıfır
  event = başarı değil**. Overflow/hook hatası, video yokluğu veya
  belirsiz pencere sahipliği varsa örnek geçersiz.
* Ayrı, zaten açık shell'de gözlemi başlat:
  ```powershell
  powershell -NoProfile -File .\observe-console.ps1 -Case minimized -Trial 1 -Seconds 20 -DisposableOfflineTestVM
  ```
  Bu script TED'i açmaz ve otomatik tıklamaz. Gözlem sırasında gerçek
  Explorer klasöründe oluşturulan `TED test only.lnk` üzerine çift tıkla.
  TED görünür, minimize değil ve kullanılabilir olmalı. Açılış süresi,
  console window/render/taskbar flaşı, TED pencere PID'si kayıt altına alınır.
* İlk açılışta normal ve minimize kısayol için her iki sırada A/A ve ABBA
  (normal/minimized/minimized/normal) en az 3 blok. Beklenmeyen flaş,
  ikinci scheduler, pencere görünmeme veya kullanıcı müdahalesi gereksinimi
  doğrudan başarısız örnek. Testler arasında normal TED tray'den çıkış;
  aktif terminal oluşturulmadığı doğrulanmalı.
* Her senaryoda TED'i X ile gizle, **aynı** kısayola tekrar çift tıkla;
  aynı PID, aynı state/localhost controller, pencere görünür olmalı.
  Yeni controller/scheduler başlatmamalı. Eski normal kısayol
  `ted.exe desktop` ve çıplak `ted.exe` çift tıklaması da ayrıca kontrol.
  Bare-exe kontrolünde çalışma dizini fixture klasörü olmalı (kendi
  sentetik `ted.toml` dosyası); başka config seçilirse test iptal.
* `headless-experimental` link'i yalnız araştırma karşılaştırması;
  conhost yoksa atlanır, OS desteği iddia edilmez. Normal ve tekrar
  açılış sonrası orphan wrapper/conhost kalıp kalmadığını kaydet.
  Exit code güvenilir değildir; CLI/MCP bunun üzerinden çalıştırılmaz.

### Pozitif kontrol: doğrudan CreateProcess

Bu kontrolü ayrı CMD, PowerShell veya script launcher dağıtmadan, zaten
açık PowerShell penceresinden Win32 no-window flag kullanarak yapın.
`setup.json` içindeki `create-no-window-control` fixture yolunu seçin.
Aynı TED binary/argüman/çalışma dizini; gözlem sırasında:

```powershell
$setup = Get-Content -LiteralPath '<fixture-root>\setup.json' -Raw | ConvertFrom-Json
$row = $setup.cases | Where-Object case -eq 'create-no-window-control'
# Önce row'un local disposable fixture, beklenen SHA/config olduğunu doğrula.
$si = New-Object System.Diagnostics.ProcessStartInfo
$si.FileName = $row.executable
$si.Arguments = $row.arguments
$si.WorkingDirectory = $row.directory
$si.UseShellExecute = $false
$si.CreateNoWindow = $true
$p = [Diagnostics.Process]::Start($si)
$p.Id
```

TED normal tray çıkışıyla durdurulur. Bu sonuç test edilen API launch'u
kanıtlar, **Explorer** sonucu değildir.

## 3. CLI, MCP, update ve rollback kabulü

```powershell
python .\verify_stdio.py --setup '<fixture-root>\setup.json' --expected-sha256 $sha --disposable-offline-test-vm
```

Doğrudan console PE (subsystem 3) için version ve sentetik config validate
exit=0; geçersiz CLI flag nonzero ve yalnız stderr; gerçek STDIO MCP
initialize/tools/list/EOF ile temiz JSON-RPC, benzersiz tool listesi ve
tool isimlerinin hash'i. Bu test **interactive shell wait** veya
desktop açılışını kanıtlamaz. GUI-subsystem deneyi ayrıca kullanıcı
onaylı isolated build ile yapılırsa `--expected-subsystem 2` parametresi
sadece pipe testini mümkün kılar, varsayılan binary değişikliği değildir.

Ayrıca gerçek interaktif `cmd.exe`, Windows PowerShell 5.1 ve pwsh
sürümünde doğrudan mutlak `ted.exe` ile, wrapper/wait hilesi olmadan:

1. `--version`, `config validate "<sentetik ted.toml>"`: prompt
   ancak komut bittikten sonra, exit=0; stdout tek doğru sonuç.
2. Geçersiz flag: prompt ancak çıkıştan sonra, `echo %errorlevel%` (cmd)
   veya `$LASTEXITCODE` (PowerShell) nonzero. Önceki komutun değerini
   okumak veya stdout/stderr'in prompt sonrasına sarkması başarısız.
3. Terminalde doğrudan `ted.exe mcp --config "<sentetik ted.toml>" --cwd "<fixture>"` ile stdin açıkken komutun gerçekten beklediğini doğrula (prompt geri dönmemeli). JSON-RPC initialize satırı, yanıt ve EOF sonrası çıkış; prompt erken dönerse test başarısız. Stdout/stderr ayrı yeni fixture dosyalarına redirect; pipeline
   input/output ve gerçek MCP handshake aynı tool names hash'iyle;
   anlık hatalar stdout protokolüne sızmamalı.
4. İkinci terminal çalışan CLI'nin prompt'unu, terminal state'ini,
   CTRL+C ve stdin okumasını bozmamalı. Hiçbir desteklenen CLI
   kullanıcısından yeni wrapper veya `start /wait` istenmez.

Update için iki **doğrulanmış exact** sürüm N/N+1, bütün TED/session/host
kapalıyken desteklenen updater'ın sentetik yerel test sunucusu ile gerçek
update/rollback (mevcut #118 sözleşmesi). Ağ veya şirket release'i yok.
N sürümü `ted.exe` yolu ve kısayol değişmeden kaldığı doğrulanır; N+1'e
yükseltildikten sonra exact hash/version, aynı kısayol ile tekrar
Explorer çift tıklama, normal CLI/MCP ve minimized/normal davranışı
test edilir. Rollback sonrası N hash/version ve aynı sonuç. Yalnız
elle EXE değişimi kısayol hedefinin aynı kaldığını gösterir, updater
kanıtı değildir. Aktif TED/terminalle update reddi korunmalı;
`--force` ile korumayı aşmayın. Gerçek kurulu kısayol, kullanıcı profili
ve binary'ye dokunmayın.

Deney sonu: tüm sentetik TED ve host'ları normal şekilde kapattıktan
sonra, yalnız rapordaki yeni fixture TEMP klasörünü ve gözlem
dosyalarını kaldırın. Mevcut kullanıcı kısayolu veya settings'e taahhüt
yok; yeni shortcut kurulum tasarımı ancak bu kanıttan sonra.

## Doğrulama sınırı

Mac'te `python3 -m unittest discover -s ted/experiments/windows-launch -p 'test_*.py'`
PE/JSON-RPC rapor ayrıştırma testlerini çalıştırır. PowerShell COM
kısayol üretimi, native WinEvent hook, Windows CLI/Explorer/video,
Win10/11 güncelleme ve rollback yalnız Windows VM'de doğrulanır.
Bu taslak kendisi ürün değişikliği veya Windows PASS iddia etmez.
