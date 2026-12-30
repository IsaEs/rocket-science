# Sesle prompt girişi (terminal paneli)

Terminal panelinin altındaki **🎙 Konuş** düğmesi (veya `Ctrl+Shift+Boşluk`) basılı tutulur,
konuşulur, bırakılınca yerel Duyu-small modeli (cipetpet-native 0.1.0, Türkçe + İngilizce) metne çevirir.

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
