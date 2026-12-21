//! In-memory log ring buffer for the tray UI's Logs tab.
//!
//! [`layer`] is a `tracing` layer that formats each event as one line (`HH:MM:SS LEVEL
//! target: message field=value`), keeps the last [`CAPACITY`] lines in a [`LogBuffer`] and
//! optionally forwards each new line to a callback (the runtime uses this to emit
//! `RuntimeEvent::Log`). Secret values are never passed to `tracing` in this crate, so none
//! reach the buffer.

// The UI is the caller; until it lands most of this is only used by tests.
#![allow(dead_code)]
// Reading the local clock is a Win32 call.
#![allow(unsafe_code)]

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use tracing::Subscriber;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::fmt::{self, MakeWriter};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// How many lines the buffer keeps.
pub const CAPACITY: usize = 2000;

/// Callback that receives each new line. It must not log through `tracing` (that would loop).
pub type LineSink = Arc<dyn Fn(String) + Send + Sync>;

/// Thread-safe ring buffer of formatted log lines.
pub struct LogBuffer {
    capacity: usize,
    lines: Mutex<VecDeque<String>>,
    forward: Mutex<Option<LineSink>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl LogBuffer {
    /// A buffer that keeps the last `capacity` lines.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            lines: Mutex::new(VecDeque::new()),
            forward: Mutex::new(None),
        }
    }

    /// Adds a line (dropping the oldest when full) and forwards it.
    pub fn push(&self, line: String) {
        let sink = lock(&self.forward).clone();
        {
            let mut lines = lock(&self.lines);
            if lines.len() >= self.capacity {
                lines.pop_front();
            }
            lines.push_back(line.clone());
        }
        if let Some(sink) = sink {
            sink(line);
        }
    }

    /// The kept lines, oldest first.
    pub fn lines(&self) -> Vec<String> {
        lock(&self.lines).iter().cloned().collect()
    }

    /// Number of kept lines.
    pub fn len(&self) -> usize {
        lock(&self.lines).len()
    }

    /// True when no line is kept.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Forgets every kept line.
    pub fn clear(&self) {
        lock(&self.lines).clear();
    }

    /// Sets (or clears) the callback that receives each new line.
    pub fn set_forward(&self, sink: Option<LineSink>) {
        *lock(&self.forward) = sink;
    }
}

/// The process-wide buffer that [`init`] feeds.
pub fn global() -> &'static Arc<LogBuffer> {
    static GLOBAL: OnceLock<Arc<LogBuffer>> = OnceLock::new();
    GLOBAL.get_or_init(|| Arc::new(LogBuffer::new(CAPACITY)))
}

/// Writes one event into the buffer when dropped (the fmt layer writes an event, then drops).
struct LineWriter {
    buffer: Arc<LogBuffer>,
    bytes: Vec<u8>,
}

impl io::Write for LineWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for LineWriter {
    fn drop(&mut self) {
        let text = String::from_utf8_lossy(&self.bytes);
        let line: String = text
            .trim_end()
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        if !line.is_empty() {
            self.buffer.push(line);
        }
    }
}

#[derive(Clone)]
struct BufferWriter(Arc<LogBuffer>);

impl<'a> MakeWriter<'a> for BufferWriter {
    type Writer = LineWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LineWriter {
            buffer: Arc::clone(&self.0),
            bytes: Vec::new(),
        }
    }
}

/// Local wall-clock time as `HH:MM:SS`.
struct LocalClock;

impl FormatTime for LocalClock {
    fn format_time(&self, w: &mut Writer<'_>) -> std::fmt::Result {
        // SAFETY: GetLocalTime takes no arguments and only reads the system clock.
        let now = unsafe { GetLocalTime() };
        write!(w, "{:02}:{:02}:{:02}", now.wHour, now.wMinute, now.wSecond)
    }
}

/// A tracing layer that records each event as a line in `buffer`.
pub fn layer<S>(buffer: Arc<LogBuffer>) -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fmt::layer()
        .with_ansi(false)
        .with_timer(LocalClock)
        .with_writer(BufferWriter(buffer))
}

/// Level from `GLANCE_LOG` (`off`, `error`, `warn`, `debug`, `trace`); info otherwise.
pub fn level_from_env() -> LevelFilter {
    match std::env::var("GLANCE_LOG").ok().as_deref() {
        Some("off") => LevelFilter::OFF,
        Some("error") => LevelFilter::ERROR,
        Some("warn") => LevelFilter::WARN,
        Some("debug") => LevelFilter::DEBUG,
        Some("trace") => LevelFilter::TRACE,
        _ => LevelFilter::INFO,
    }
}

/// Installs the global subscriber: the [`global`] buffer, and stderr too when `to_stderr`.
/// Does nothing (and returns false) when a subscriber is already installed.
pub fn init(to_stderr: bool) -> bool {
    let stderr_layer = to_stderr.then(|| {
        fmt::layer()
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .with_timer(LocalClock)
    });
    tracing_subscriber::registry()
        .with(level_from_env())
        .with(layer(Arc::clone(global())))
        .with(stderr_layer)
        .try_init()
        .is_ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn ring_keeps_the_last_lines() {
        let buffer = LogBuffer::new(3);
        for index in 0..5 {
            buffer.push(format!("line {index}"));
        }
        assert_eq!(buffer.lines(), vec!["line 2", "line 3", "line 4"]);
        buffer.clear();
        assert!(buffer.is_empty());
    }

    #[test]
    fn capacity_is_at_least_one() {
        let buffer = LogBuffer::new(0);
        buffer.push("first".to_string());
        buffer.push("second".to_string());
        assert_eq!(buffer.lines(), vec!["second"]);
        assert_eq!(buffer.len(), 1);
        assert!(!buffer.is_empty());
    }

    #[test]
    fn forwarding_starts_and_stops() {
        use std::sync::Mutex;

        let buffer = LogBuffer::new(10);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        buffer.set_forward(Some(Arc::new(move |line| {
            if let Ok(mut seen) = sink.lock() {
                seen.push(line);
            }
        })));
        buffer.push("one".to_string());
        buffer.set_forward(None);
        buffer.push("two".to_string());
        assert_eq!(*seen.lock().unwrap(), vec!["one"]);
        // Lines are kept either way.
        assert_eq!(buffer.lines(), vec!["one", "two"]);
    }

    #[test]
    fn writer_trims_and_flattens_lines() {
        use std::io::Write;

        let buffer = Arc::new(LogBuffer::new(10));
        let mut writer = LineWriter {
            buffer: Arc::clone(&buffer),
            bytes: Vec::new(),
        };
        writer.write_all(b"hello\tworld\r\n").unwrap();
        writer.flush().unwrap();
        drop(writer);
        // A whitespace-only event writes nothing.
        let mut blank = LineWriter {
            buffer: Arc::clone(&buffer),
            bytes: Vec::new(),
        };
        blank.write_all(b" \r\n").unwrap();
        drop(blank);
        assert_eq!(buffer.lines(), vec!["hello world"]);
    }

    #[test]
    fn global_buffer_is_shared() {
        assert!(Arc::ptr_eq(global(), global()));
    }

    #[test]
    fn layer_formats_events_and_forwards() {
        let buffer = Arc::new(LogBuffer::new(CAPACITY));
        let forwarded = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&forwarded);
        buffer.set_forward(Some(Arc::new(move |_line| {
            counter.fetch_add(1, Ordering::SeqCst);
        })));
        let subscriber = tracing_subscriber::registry().with(layer(Arc::clone(&buffer)));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(port = 47801, "listening");
            tracing::warn!("two\nlines");
        });
        let lines = buffer.lines();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("INFO"), "{}", lines[0]);
        assert!(lines[0].contains("listening"));
        assert!(lines[0].contains("port=47801"));
        assert!(lines[1].contains("WARN") && lines[1].contains("two lines"));
        assert_eq!(forwarded.load(Ordering::SeqCst), 2);
    }
}
