//! Aynı PIST_HOME için tek pencere: ikinci pencere başlangıçta ve kapanışta ortak dosyalarda
//! (control.json, state) yarış çıkarmasın diye ev klasöründe dışlayıcı bir kilit dosyası tutulur.
//! Windows'ta kilit, dosyayı paylaşımsız açarak alınır ve süreç bitince (çökse bile) kendiliğinden düşer.

use std::fs::{File, OpenOptions};
use std::io;

pub struct Guard {
    _file: File,
}

/// `Ok(None)`: aynı ev klasörünü başka bir pencere tutuyor.
pub fn acquire() -> io::Result<Option<Guard>> {
    let home = pist::config::home()?;
    std::fs::create_dir_all(&home)?;
    let path = home.join("window.lock");
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    match options.open(&path) {
        Ok(file) => Ok(Some(Guard { _file: file })),
        #[cfg(windows)]
        Err(e) if matches!(e.raw_os_error(), Some(32) | Some(33)) => Ok(None),
        Err(e) => Err(e),
    }
}
