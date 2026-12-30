//! Push-to-talk voice input for the agent terminal.
//!
//! Audio never leaves the PC: the terminal view captures the microphone and
//! sends 16 kHz mono samples here, a local Duyu-small model (cipetpet-native)
//! turns them into text, and the person edits the text before it is typed into
//! one exact terminal session. This module never presses Enter.
//!
//! `Voice` is the bounded, model-free state machine (always compiled, tested
//! on synthetic audio). `engine` wraps the speech model behind the `voice`
//! cargo feature; without it the terminal reports voice as unavailable.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub const RATE: usize = 16_000;
/// One recording is at most this long; the view stops it at the same limit.
pub const MAX_SECONDS: usize = 30;
pub const MAX_SAMPLES: usize = MAX_SECONDS * RATE;
/// A single push (the view sends about a quarter second) may not exceed this.
pub const MAX_PUSH_SAMPLES: usize = 2 * RATE;
/// Text typed into a terminal from one take.
pub const MAX_TEXT_CHARS: usize = 2000;
/// An unfinished take is dropped after this long without being committed.
const TAKE_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceError {
    Busy,
    Stale,
    Phase(&'static str),
    TooLong,
    BadAudio,
    TooQuiet,
    WrongSession,
    EmptyText,
}

impl std::fmt::Display for VoiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "Başka bir ses kaydı sürüyor.",
            Self::Stale => "Bu ses kaydı artık geçerli değil; yeniden kaydedin.",
            Self::Phase(m) => m,
            Self::TooLong => "Kayıt en fazla 30 saniye olabilir.",
            Self::BadAudio => "Ses verisi geçersiz.",
            Self::TooQuiet => "Ses duyulmadı; mikrofonu kontrol edip yeniden deneyin.",
            Self::WrongSession => "Metin yalnızca kaydın başladığı terminal oturumuna yazılabilir.",
            Self::EmptyText => "Yazılacak metin boş.",
        })
    }
}
impl std::error::Error for VoiceError {}

enum Phase {
    Recording,
    Transcribing,
    Ready(String),
}

struct Take {
    epoch: u64,
    session_id: String,
    samples: Vec<f32>,
    phase: Phase,
    cancel: Arc<AtomicBool>,
    started: Instant,
}

#[derive(Default)]
struct Inner {
    next_epoch: u64,
    take: Option<Take>,
}

/// One take at a time. Every operation names the epoch it belongs to, so a
/// late result of a cancelled or replaced take can never reach a terminal.
#[derive(Clone, Default)]
pub struct Voice {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Level {
    pub seconds: f32,
    pub full: bool,
}

pub struct Transcription {
    pub epoch: u64,
    pub samples: Vec<f32>,
    pub cancel: Arc<AtomicBool>,
}

impl Voice {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Start a take for exactly this terminal session id.
    pub fn begin(&self, session_id: &str) -> Result<u64, VoiceError> {
        let mut inner = self.lock();
        if let Some(t) = &inner.take {
            // A take nobody finished must not lock voice forever.
            if t.started.elapsed() < TAKE_TTL && !matches!(t.phase, Phase::Ready(_)) {
                return Err(VoiceError::Busy);
            }
            t.cancel.store(true, Ordering::SeqCst);
        }
        inner.next_epoch += 1;
        let epoch = inner.next_epoch;
        inner.take = Some(Take {
            epoch,
            session_id: session_id.to_string(),
            samples: Vec::new(),
            phase: Phase::Recording,
            cancel: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
        });
        Ok(epoch)
    }

    fn take_mut(inner: &mut Inner, epoch: u64) -> Result<&mut Take, VoiceError> {
        match inner.take.as_mut() {
            Some(t) if t.epoch == epoch => Ok(t),
            _ => Err(VoiceError::Stale),
        }
    }

    pub fn push(&self, epoch: u64, pcm: &[f32]) -> Result<Level, VoiceError> {
        if pcm.len() > MAX_PUSH_SAMPLES || pcm.iter().any(|s| !s.is_finite() || s.abs() > 1.5) {
            return Err(VoiceError::BadAudio);
        }
        let mut inner = self.lock();
        let t = Self::take_mut(&mut inner, epoch)?;
        if !matches!(t.phase, Phase::Recording) {
            return Err(VoiceError::Phase("Kayıt zaten durduruldu."));
        }
        let room = MAX_SAMPLES - t.samples.len();
        t.samples.extend_from_slice(&pcm[..pcm.len().min(room)]);
        Ok(Level {
            seconds: t.samples.len() as f32 / RATE as f32,
            full: t.samples.len() >= MAX_SAMPLES,
        })
    }

    /// Stop recording and hand the audio to the transcriber.
    pub fn stop(&self, epoch: u64) -> Result<Transcription, VoiceError> {
        let mut inner = self.lock();
        let t = Self::take_mut(&mut inner, epoch)?;
        if !matches!(t.phase, Phase::Recording) {
            return Err(VoiceError::Phase("Kayıt zaten durduruldu."));
        }
        // Under a quarter second or pure digital silence: nothing to recognise.
        let peak = t.samples.iter().fold(0f32, |m, s| m.max(s.abs()));
        if t.samples.len() < RATE / 4 || peak < 0.002 {
            inner.take = None;
            return Err(VoiceError::TooQuiet);
        }
        let t = Self::take_mut(&mut inner, epoch)?;
        t.phase = Phase::Transcribing;
        Ok(Transcription {
            epoch,
            samples: std::mem::take(&mut t.samples),
            cancel: t.cancel.clone(),
        })
    }

    /// Store the recognised text. False when the take was cancelled meanwhile.
    pub fn finish(&self, epoch: u64, text: String) -> bool {
        let mut inner = self.lock();
        match Self::take_mut(&mut inner, epoch) {
            Ok(t) if matches!(t.phase, Phase::Transcribing) && !t.cancel.load(Ordering::SeqCst) => {
                t.phase = Phase::Ready(text);
                true
            }
            _ => false,
        }
    }

    /// The transcription failed; free the slot (only for the same epoch).
    pub fn fail(&self, epoch: u64) {
        let mut inner = self.lock();
        if inner.take.as_ref().is_some_and(|t| t.epoch == epoch) {
            inner.take = None;
        }
    }

    /// Drop the current take. Idempotent; stops a running transcription.
    pub fn cancel(&self) {
        let mut inner = self.lock();
        if let Some(t) = inner.take.take() {
            t.cancel.store(true, Ordering::SeqCst);
        }
    }

    pub fn session_of(&self, epoch: u64) -> Result<String, VoiceError> {
        let mut inner = self.lock();
        Self::take_mut(&mut inner, epoch).map(|t| t.session_id.clone())
    }

    /// Consume a ready take for `session_id` and return the cleaned text to
    /// type. The result never contains a control character, so it cannot press
    /// Enter, Escape or start an escape sequence.
    pub fn commit(&self, epoch: u64, session_id: &str, edited: &str) -> Result<String, VoiceError> {
        let mut inner = self.lock();
        let t = Self::take_mut(&mut inner, epoch)?;
        if !matches!(t.phase, Phase::Ready(_)) {
            return Err(VoiceError::Phase("Metin henüz hazır değil."));
        }
        if t.session_id != session_id {
            return Err(VoiceError::WrongSession);
        }
        let text = clean_text(edited);
        if text.is_empty() {
            return Err(VoiceError::EmptyText);
        }
        inner.take = None;
        Ok(text)
    }

    /// The text of a ready take, for showing in the editor.
    pub fn ready_text(&self, epoch: u64) -> Option<String> {
        let mut inner = self.lock();
        match Self::take_mut(&mut inner, epoch) {
            Ok(Take {
                phase: Phase::Ready(t),
                ..
            }) => Some(t.clone()),
            _ => None,
        }
    }
}

/// Single line, no control characters (Enter, Tab, Esc, DEL, C1, line and
/// paragraph separators, bidi overrides), whitespace collapsed, bounded.
pub fn clean_text(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        let blank = c.is_whitespace() || c.is_control();
        let hidden = matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
        if hidden {
            continue;
        }
        if blank {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
        if out.chars().count() >= MAX_TEXT_CHARS {
            break;
        }
    }
    out
}

/// Convert little-endian signed 16-bit samples, as sent by the terminal view.
pub fn pcm16_to_f32(bytes: &[u8]) -> Result<Vec<f32>, VoiceError> {
    if !bytes.len().is_multiple_of(2) || bytes.len() / 2 > MAX_PUSH_SAMPLES {
        return Err(VoiceError::BadAudio);
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
        .collect())
}

#[cfg(feature = "voice")]
pub mod engine {
    //! Speech model: installed only when the person asks, then fully offline.
    use super::RATE;
    use cipetpet_native::{Duyu, Mode, ModelRegistry, registry::Progress};
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, atomic::AtomicBool};
    use std::time::{Duration, Instant};

    /// The loaded model is released after this long without use (RAM).
    pub const IDLE_UNLOAD: Duration = Duration::from_secs(120);

    #[derive(Debug, Clone, serde::Serialize)]
    pub struct Status {
        pub available: bool,
        pub installed: bool,
        pub platform: String,
        pub model_bytes: u64,
        pub runtime_bytes: u64,
        pub error: Option<String>,
    }

    pub struct Engine {
        root: PathBuf,
        loaded: Mutex<Option<(Duyu, Instant)>>,
    }

    fn registry(root: &Path) -> Result<ModelRegistry, String> {
        ModelRegistry::open(root).map_err(|e| format!("Ses modeli: {} ({e})", e.code()))
    }

    impl Engine {
        pub fn new(root: PathBuf) -> Self {
            Self {
                root,
                loaded: Mutex::new(None),
            }
        }

        pub fn status(&self) -> Status {
            match registry(&self.root).and_then(|r| {
                r.info()
                    .map_err(|e| format!("Ses modeli: {} ({e})", e.code()))
            }) {
                Ok(i) => Status {
                    available: true,
                    installed: i.installed,
                    platform: i.platform,
                    model_bytes: i.model_bytes,
                    runtime_bytes: i.runtime_bytes,
                    error: None,
                },
                Err(error) => Status {
                    available: false,
                    installed: false,
                    platform: String::new(),
                    model_bytes: 0,
                    runtime_bytes: 0,
                    error: Some(error),
                },
            }
        }

        /// Blocking download of the pinned model and runtime. Call only after
        /// the person asked for it.
        pub fn install(
            &self,
            cancel: &AtomicBool,
            progress: impl FnMut(Progress),
        ) -> Result<(), String> {
            registry(&self.root)?
                .install(cancel, progress)
                .map_err(|e| format!("Ses modeli indirilemedi: {} ({e})", e.code()))
        }

        pub fn remove(&self) -> Result<(), String> {
            self.unload();
            registry(&self.root)?
                .remove()
                .map_err(|e| format!("Ses modeli silinemedi: {} ({e})", e.code()))
        }

        pub fn unload(&self) {
            *self.loaded.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }

        /// Drop the model when it has been idle; returns true when dropped.
        pub fn unload_if_idle(&self) -> bool {
            let mut g = self.loaded.lock().unwrap_or_else(|p| p.into_inner());
            if g.as_ref()
                .is_some_and(|(_, at)| at.elapsed() >= IDLE_UNLOAD)
            {
                *g = None;
                return true;
            }
            false
        }

        pub fn transcribe(&self, pcm: &[f32], cancel: &AtomicBool) -> Result<String, String> {
            let mut g = self.loaded.lock().unwrap_or_else(|p| p.into_inner());
            if g.is_none() {
                let model = registry(&self.root)?
                    .load()
                    .map_err(|e| format!("Ses modeli yüklenemedi: {} ({e})", e.code()))?;
                *g = Some((model, Instant::now()));
            }
            let (model, at) = g.as_mut().ok_or("Ses modeli yok")?;
            let result = model
                .transcribe(pcm, RATE as u32, Mode::default(), cancel)
                .map_err(|e| format!("Ses tanınamadı: {} ({e})", e.code()));
            *at = Instant::now();
            result.map(|t| t.text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f32) -> Vec<f32> {
        (0..(seconds * RATE as f32) as usize)
            .map(|i| 0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin())
            .collect()
    }

    fn feed(v: &Voice, epoch: u64, pcm: &[f32]) -> Level {
        let mut last = Level {
            seconds: 0.0,
            full: false,
        };
        for c in pcm.chunks(4000) {
            last = v.push(epoch, c).unwrap();
        }
        last
    }

    #[test]
    fn happy_path_returns_clean_text_for_the_same_session_only() {
        let v = Voice::default();
        let e = v.begin("sess-a").unwrap();
        feed(&v, e, &tone(1.0));
        let t = v.stop(e).unwrap();
        assert_eq!(t.samples.len(), RATE);
        assert!(v.finish(e, "merhaba dünya".into()));
        assert_eq!(v.ready_text(e).as_deref(), Some("merhaba dünya"));
        assert_eq!(v.commit(e, "sess-b", "x"), Err(VoiceError::WrongSession));
        assert_eq!(
            v.commit(e, "sess-a", " merhaba  dünya \n").unwrap(),
            "merhaba dünya"
        );
        // consumed: a second commit cannot type it again
        assert_eq!(v.commit(e, "sess-a", "merhaba"), Err(VoiceError::Stale));
    }

    #[test]
    fn recording_is_bounded_to_thirty_seconds() {
        let v = Voice::default();
        let e = v.begin("s").unwrap();
        let level = feed(&v, e, &tone(31.0));
        assert!(level.full);
        assert_eq!(level.seconds, MAX_SECONDS as f32);
        assert_eq!(v.stop(e).unwrap().samples.len(), MAX_SAMPLES);
        assert_eq!(
            v.push(e, &[0.1]),
            Err(VoiceError::Phase("Kayıt zaten durduruldu."))
        );
    }

    #[test]
    fn bad_audio_and_oversized_pushes_are_refused() {
        let v = Voice::default();
        let e = v.begin("s").unwrap();
        assert_eq!(v.push(e, &[f32::NAN]), Err(VoiceError::BadAudio));
        assert_eq!(v.push(e, &[40.0]), Err(VoiceError::BadAudio));
        assert_eq!(
            v.push(e, &vec![0.1; MAX_PUSH_SAMPLES + 1]),
            Err(VoiceError::BadAudio)
        );
        assert_eq!(pcm16_to_f32(&[1, 2, 3]), Err(VoiceError::BadAudio));
        assert_eq!(pcm16_to_f32(&0x4000i16.to_le_bytes()).unwrap(), vec![0.5]);
    }

    #[test]
    fn silence_and_blips_never_reach_the_model() {
        let v = Voice::default();
        let e = v.begin("s").unwrap();
        feed(&v, e, &vec![0.0; RATE]);
        assert_eq!(v.stop(e).err(), Some(VoiceError::TooQuiet));
        let e = v.begin("s").unwrap();
        feed(&v, e, &tone(0.1));
        assert_eq!(v.stop(e).err(), Some(VoiceError::TooQuiet));
        assert!(v.begin("s").is_ok(), "slot is free again");
    }

    #[test]
    fn one_take_at_a_time_and_cancel_makes_late_results_stale() {
        let v = Voice::default();
        let e = v.begin("s").unwrap();
        assert_eq!(v.begin("s"), Err(VoiceError::Busy));
        feed(&v, e, &tone(1.0));
        let t = v.stop(e).unwrap();
        v.cancel();
        assert!(
            t.cancel.load(Ordering::SeqCst),
            "running transcription is told to stop"
        );
        assert!(!v.finish(e, "geç gelen sonuç".into()));
        assert_eq!(v.commit(e, "s", "geç gelen sonuç"), Err(VoiceError::Stale));
        // a new take is a new epoch; the old epoch stays dead
        let e2 = v.begin("s").unwrap();
        assert_ne!(e, e2);
        assert_eq!(v.push(e, &[0.1]), Err(VoiceError::Stale));
    }

    #[test]
    fn a_finished_take_can_be_replaced_but_a_running_one_cannot() {
        let v = Voice::default();
        let e = v.begin("s").unwrap();
        feed(&v, e, &tone(1.0));
        v.stop(e).unwrap();
        assert_eq!(v.begin("s"), Err(VoiceError::Busy), "transcribing");
        assert!(v.finish(e, "a".into()));
        let e2 = v.begin("t").unwrap();
        assert_eq!(v.commit(e, "s", "a"), Err(VoiceError::Stale));
        assert_eq!(v.session_of(e2).unwrap(), "t");
    }

    #[test]
    fn commit_needs_ready_text_and_nonempty_result() {
        let v = Voice::default();
        let e = v.begin("s").unwrap();
        assert!(matches!(v.commit(e, "s", "x"), Err(VoiceError::Phase(_))));
        feed(&v, e, &tone(1.0));
        v.stop(e).unwrap();
        v.finish(e, "a".into());
        assert_eq!(
            v.commit(e, "s", " \r\n\t\u{1b}"),
            Err(VoiceError::EmptyText)
        );
        assert!(v.commit(e, "s", "tamam").is_ok());
    }

    #[test]
    fn text_can_never_press_enter_or_inject_escape_sequences() {
        assert_eq!(clean_text("ls\r\nrm -rf /\n"), "ls rm -rf /");
        assert_eq!(
            clean_text("a\u{1b}[2Jb\u{7f}\u{85}c\u{2028}d"),
            "a [2Jb c d"
        );
        assert_eq!(clean_text("\u{202e}gnp.exe"), "gnp.exe");
        assert_eq!(clean_text("  İş\tyerinde   ğüşiöç  "), "İş yerinde ğüşiöç");
        let long = "ş".repeat(5000);
        assert_eq!(clean_text(&long).chars().count(), MAX_TEXT_CHARS);
        assert!(!clean_text("x\r").contains(['\r', '\n']));
    }
}

#[cfg(all(test, feature = "voice"))]
mod real_model {
    //! Needs the downloaded model and runtime (about 70 MB): run by hand with
    //! `TED_VOICE_TEST_WAV=speech.wav cargo test --lib real_model -- --ignored --nocapture`.
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    #[ignore = "downloads the speech model"]
    fn installs_offline_and_transcribes_a_wav() {
        let wav = std::env::var("TED_VOICE_TEST_WAV").expect("TED_VOICE_TEST_WAV");
        let (pcm, rate) = cipetpet_native::read_wav(&wav).unwrap();
        assert_eq!(rate as usize, RATE, "feed 16 kHz mono");
        let dir = tempfile::tempdir().unwrap();
        let engine = engine::Engine::new(dir.path().join("voice"));
        assert!(!engine.status().installed);
        let cancel = AtomicBool::new(false);
        let t = Instant::now();
        engine.install(&cancel, |_| {}).unwrap();
        println!("install {:?}", t.elapsed());
        assert!(engine.status().installed);
        let t = Instant::now();
        let text = engine.transcribe(&pcm, &cancel).unwrap();
        println!("first transcribe (load + run) {:?}: {text}", t.elapsed());
        let t = Instant::now();
        let again = engine.transcribe(&pcm, &cancel).unwrap();
        println!("second transcribe {:?}: {again}", t.elapsed());
        assert_eq!(text, again);
        assert!(!text.trim().is_empty());
        engine.remove().unwrap();
        assert!(!engine.status().installed);
    }
}
