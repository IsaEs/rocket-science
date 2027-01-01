# Sesle prompt girişi (terminal paneli)

> **Yeni özellik, gerçek mikrofonla denenmedi.** Sentetik konuşmayla Linux ve Windows CI'da model kurulumu ve tanıma doğrulandı; mikrofon izni (WebView2), VDI ses yönlendirmesi, Türkçe karakterlerin terminale yazılması ve düğme/kısayol akışı henüz gerçek kullanımda görülmedi.

Terminal panelinin altındaki **🎙 Tıkla konuş** düğmesiyle mikrofon açılır;
konuşma sonrası sessizlik (varsayılan 2 sn, kayıt panelindeki seçimle 1–5 sn) kaydı
otomatik bitirir. Tekrar tıklama elle durdurur; İptal/Esc kaydı bırakır. İlk konuşmayı
en fazla 10 sn bekler, kayıt 30 sn ile sınırlıdır. Yerel RMS eşikleyici konuşma
benzeri sesi saptar; gürültülü mikrofonda yanlış tetiklenebilir. **🎙 Konuş** düğmesi
(veya `Ctrl+Shift+Boşluk`) eski basılı tutma seçeneği olarak kalır.
Her iki yolda da yerel Duyu-small modeli (cipetpet-native 0.1.0, Türkçe + İngilizce)
sesi metne çevirir.

Tıkla konuş yolunda tanınan ham metin otomatik olarak model iyileştirme için
hazırlanır. Yapılandırılmış iç AI modeline yalnızca **Windows yerel onay penceresinde
tam metin ve HTTPS hedefi onaylandıktan sonra** tek istek gönderilir; ses gönderilmez.
Mevcut prompt iyileştirme korumaları, hedef özeti ve boyut sınırları aynen uygulanır.
Model yoksa/başarısızsa, kullanıcı reddederse ya da korunan ifadeler değişmişse mevcut
metin korunur. Öneriyi inceleyip düzenleyebilir veya Ham metne dön seçeneğini
kullanabilirsiniz; hiçbir model yanıtı otomatik olarak terminale yazılmaz.

- Ses bu bilgisayardan çıkmaz. Mikrofonu terminal paneli okur; tanıma TED'in içinde, çevrimdışı çalışır.
- Kayıt en fazla 30 sn. Metin önce düzenleme kutusunda gösterilir; **Terminale yaz** yalnızca kaydın
  başladığı oturuma yazar (oturum kimliği birebir eşleşmeli) ve **Enter göndermez**. Kontrol karakterleri
  (satır sonu, Esc, Tab…) metinden atılır. İptal her an mümkündür.
- Model ilk kullanımda, yalnızca "Modeli indir" düğmesine basılırsa iner (~70 MB: model 55,8 MB + ONNX Runtime 14,3 MB).
  Adresler: `github.com`, `release-assets.githubusercontent.com`, `files.pythonhosted.org`. Önbellek: TED durum klasörü altında `voice/`.
- Model RAM'e ilk tanımada yüklenir, 2 dk kullanılmazsa bırakılır.
- Derleme: `voice` özelliği varsayılan açıktır (~+2 MB: indirme için HTTP istemcisi). Çıkarmak için
  `cargo build --no-default-features`; düğme gizlenir, tüm komutlar "ses yok" döner.

Elle deneme (gerçek model, sentetik konuşma): `TED_VOICE_TEST_WAV=konusma16k.wav cargo test --lib real_model -- --ignored --nocapture`
(16 kHz mono WAV gerekir).

## Lisanslar (2026-12-30 kontrolü)
- Yeni bağımlılıklar (cipetpet-core/-native 0.1.0, ort 2.0.0-rc.14, reqwest, rustls, ring, zip, rustfft, hound, vb.; `cargo metadata` ile 51 yeni paket): hepsi izin verici lisans
  (MIT, Apache-2.0, ISC, BSD-3-Clause, Unicode-3.0, Zlib). Yeni copyleft yok. `ring`: Apache-2.0 AND ISC.
  Not: `ort` hâlâ sürüm adayı (rc.14); cipetpet-native sürümü `=0.1.0` ve `ort =2.0.0-rc.14` sabitler.
- ONNX Runtime 1.30.0 (Microsoft, MIT): TED'e gömülmez; indirme anında PyPI tekerinden alınıp SHA-256 ile doğrulanır.
- Model Duyu-small INT8: paket başlığı Apache-2.0 diyor (kaynak: Hugging Face KaanAydinli/Duyu-small). Üst kaynağın lisansını bu ortamdan
  doğrulayamadım (huggingface.co kapalı); modeli TED'le birlikte dağıtmıyoruz, yalnızca kullanıcı isteyince indiriliyor.

## Bozuk veya yarım indirme
İndirme önce `.duyu-install-*` hazırlık klasörüne yapılır, boyut ve SHA-256 doğrulandıktan sonra tek hamlede yerine taşınır. Öldürülmüş indirmenin 10 dk'dan eski
hazırlık klasörleri sonraki indirmede silinir. Dosyalar bozuksa veya kurulum yarımsa TED bir kez siler ve yeniden indirir; tanıma sırasında bozukluk görülürse
`corrupt_digest` hatası çıkar ve panel "Modeli sil" ile temizlenebilir. Çöken bir indirme görevi `running` durumunu takılı bırakmaz.

Bilinen sınır (Windows CI'da bulundu): ONNX Runtime bir süreçte bir kez yüklenir ve bırakılmaz; tanıma yapıldıysa `onnxruntime.dll` TED kapanana kadar kilitli kalır,
"Modeli sil" bu durumda "TED'i kapatıp yeniden açın" der. Hiç tanıma yapılmadıysa silme çalışır.

Test sesinin kaynağı: `tests/fixtures/voice-tr-16k.wav`, espeak-ng (`-v tr -s 130`, "merhaba dünya, bugün hava çok güzel") ile üretilip 16 kHz mono 16-bit'e çevrilmiş
sentetik konuşmadır; gerçek kişi sesi içermez.

## Voice control of the local UI (Hangar)

In Settings → AI · Arayüz eylemleri, **Konuş** starts microphone capture
only on an explicit click, after verifying the installed local model. Speech
recognition uses the same Cipetpet runtime as terminal dictation; no audio is
sent to a provider. Model/microphone setup (including permission) has its own
30-second deadline; only authorized, visible, focused capture starts the
10-second no-speech clock and 30-second total recording budget. The UI stops
after about two seconds of detected quiet after speech, on manual stop/cancel,
or at the hard 30-second capture limit. A temporary visible native permission
dialog blur is allowed only before capture; hiding or losing focus during
capture cancels its exact epoch and releases the microphone. Queued PCM cannot
cross that focus boundary. Silence detection uses PCM energy, not semantic
speech; background noise may require manual stop.

The editable transcript alone, wrapped in a fixed local-action classification
instruction, can be sent to the existing configured default internal AI model.
First preview the exact target and outgoing text; the send then requires the
existing native Windows confirmation. No tool calls, ambient application
content, issue/terminal history or audio are included. The model may abstain
or propose exactly one of the typed local presentation actions:
open/close Output, show Output errors, open Today, Performance or Agent Manager, show verified-live agent records, or search the local agent inventory by a single exact Jira key. The search key must appear unambiguously in the transcript and only local records are read (not Jira). The proposal goes through the same
strict validator and individual human-reviewed application as the existing
manual JSON UI. A model error or unsupported/ambiguous response preserves the
transcript. No shell, deploy, PR approval, file writes or arbitrary selectors.
The capture is purpose-bound; another active terminal speech review is not
replaced. Windows/VDI microphone permission/recognition remain native
acceptance checks; synthetic tests exercise the exact dashboard entry path.
