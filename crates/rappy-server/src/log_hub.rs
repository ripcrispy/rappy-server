//! The live log for the admin console: every log line the server writes is also kept (the last `KEEP`) and
//! broadcast, so the console can show recent lines and then follow new ones.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use tokio::sync::broadcast;
use tracing_subscriber::fmt::MakeWriter;

const KEEP: usize = 1000;

pub struct LogHub {
    recent: Mutex<VecDeque<String>>,
    tx: broadcast::Sender<String>,
}

/// The process-wide hub (logging is process-wide too).
pub fn hub() -> &'static LogHub {
    static HUB: OnceLock<LogHub> = OnceLock::new();
    HUB.get_or_init(|| LogHub {
        recent: Mutex::new(VecDeque::with_capacity(KEEP)),
        tx: broadcast::channel(256).0,
    })
}

impl LogHub {
    pub fn push(&self, line: String) {
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        if recent.len() == KEEP {
            recent.pop_front();
        }
        recent.push_back(line.clone());
        drop(recent);
        let _ = self.tx.send(line); // no listeners is fine
    }

    pub fn recent(&self) -> Vec<String> {
        self.recent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }
}

/// A `tracing` writer that also hands each line to the hub (terminal colour codes removed).
pub struct Tee<M>(pub M);

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for Tee<M> {
    type Writer = TeeWriter<M::Writer>;
    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter(self.0.make_writer())
    }
}

pub struct TeeWriter<W>(W);

impl<W: Write> Write for TeeWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(buf)?;
        // tracing formats a whole event and writes it at once.
        for line in String::from_utf8_lossy(&buf[..n])
            .lines()
            .filter(|l| !l.is_empty())
        {
            hub().push(strip_ansi(line));
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Remove `ESC [ … letter` sequences.
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_kept_capped_and_cleaned() {
        assert_eq!(
            strip_ansi("\u{1b}[2m12:00\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m hi"),
            "12:00  INFO hi"
        );
        let mut rx = hub().subscribe();
        let mut w = TeeWriter(Vec::new());
        w.write_all(b"first line\nsecond line\n").unwrap();
        assert_eq!(
            w.0, b"first line\nsecond line\n",
            "passed through unchanged"
        );
        assert_eq!(rx.try_recv().unwrap(), "first line");
        assert_eq!(rx.try_recv().unwrap(), "second line");
        for i in 0..KEEP + 5 {
            hub().push(format!("line {i}"));
        }
        let recent = hub().recent();
        assert_eq!(recent.len(), KEEP);
        assert_eq!(recent.last().unwrap(), &format!("line {}", KEEP + 4));
    }
}
