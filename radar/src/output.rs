use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, OnceLock};

const OUTPUT_CHUNK_SIZE: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

pub trait OutputSink: Send + Sync {
    fn write(&self, stream: OutputStream, bytes: &[u8]) -> io::Result<()>;
}

static OUTPUT_SINK: OnceLock<Mutex<Option<Arc<dyn OutputSink>>>> = OnceLock::new();

fn sink_slot() -> &'static Mutex<Option<Arc<dyn OutputSink>>> {
    OUTPUT_SINK.get_or_init(|| Mutex::new(None))
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub struct OutputGuard {
    previous: Option<Arc<dyn OutputSink>>,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl Drop for OutputGuard {
    fn drop(&mut self) {
        let mut current = sink_slot()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *current = self.previous.take();
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub fn install_sink(sink: Arc<dyn OutputSink>) -> io::Result<OutputGuard> {
    let mut current = sink_slot()
        .lock()
        .map_err(|_| io::Error::other("CLI output sink lock is poisoned"))?;
    let previous = current.replace(sink);
    Ok(OutputGuard { previous })
}

fn current_sink() -> io::Result<Option<Arc<dyn OutputSink>>> {
    sink_slot()
        .lock()
        .map(|sink| sink.clone())
        .map_err(|_| io::Error::other("CLI output sink lock is poisoned"))
}

struct SinkWriter {
    sink: Arc<dyn OutputSink>,
    stream: OutputStream,
}

impl Write for SinkWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for chunk in bytes.chunks(OUTPUT_CHUNK_SIZE) {
            self.sink.write(self.stream, chunk)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write(stream: OutputStream, args: fmt::Arguments<'_>) -> io::Result<()> {
    if let Some(sink) = current_sink()? {
        SinkWriter { sink, stream }.write_fmt(args)
    } else {
        match stream {
            OutputStream::Stdout => io::stdout().lock().write_fmt(args),
            OutputStream::Stderr => io::stderr().lock().write_fmt(args),
        }
    }
}

pub fn stdout(args: fmt::Arguments<'_>) -> io::Result<()> {
    write(OutputStream::Stdout, args)
}

pub fn stderr(args: fmt::Arguments<'_>) -> io::Result<()> {
    write(OutputStream::Stderr, args)
}

// Preserve the HTTP client's existing process-stderr behavior, including
// daemon subprocess routing. This is intentionally NOT the IPC output sink.
pub(crate) fn http_diagnostics() -> Arc<dyn crate::client::HttpDiagnosticSink> {
    struct ProcessStderr;
    impl crate::client::HttpDiagnosticSink for ProcessStderr {
        fn emit(&self, event: crate::client::HttpDiagnostic<'_>) {
            eprintln!("{event}");
        }
    }
    Arc::new(ProcessStderr)
}
