//! Durum yazan işlemler (profil, düzen, sürüm) ve onların okuduğu başlatmalar gönderildiği sırayla
//! çalışır; böylece bir başlatma, sırada bekleyen daha yeni bir kaydın öncesindeki eski kaynakla çalışmaz.

static QUEUE: (std::sync::Mutex<(u64, u64)>, std::sync::Condvar) =
    (std::sync::Mutex::new((0, 0)), std::sync::Condvar::new());

pub fn ticket() -> u64 {
    let mut q = QUEUE.0.lock().unwrap_or_else(|e| e.into_inner());
    let t = q.0;
    q.0 += 1;
    t
}

pub fn turn<T>(ticket: u64, work: impl FnOnce() -> T) -> T {
    let mut q = QUEUE.0.lock().unwrap_or_else(|e| e.into_inner());
    while q.1 != ticket {
        q = QUEUE.1.wait(q).unwrap_or_else(|e| e.into_inner());
    }
    drop(q);
    // Sıra, iş paniklese bile ilerler.
    struct Advance;
    impl Drop for Advance {
        fn drop(&mut self) {
            let mut q = QUEUE.0.lock().unwrap_or_else(|e| e.into_inner());
            q.1 += 1;
            QUEUE.1.notify_all();
        }
    }
    let _advance = Advance;
    work()
}
