//! The last log lines, kept for the helper's window; every line also goes to standard error.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Mutex, MutexGuard};

/// How many lines are kept.
const CAPACITY: usize = 500;
/// Longer lines are cut, so an answer with all of them stays small.
const MAX_CHARS: usize = 400;

static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn lines() -> MutexGuard<'static, VecDeque<String>> {
    LINES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The kept lines, oldest first.
pub fn recent() -> Vec<String> {
    lines().iter().cloned().collect()
}

/// Writes whole events, as the `tracing` formatter hands them over.
pub struct Tee;

impl Write for Tee {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut kept = lines();
        for line in String::from_utf8_lossy(bytes).lines() {
            if kept.len() >= CAPACITY {
                kept.pop_front();
            }
            kept.push_back(line.chars().take(MAX_CHARS).collect());
        }
        drop(kept);
        io::stderr().write_all(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_lines() {
        for number in 0..CAPACITY + 3 {
            Tee.write_all(format!("line {number}\n").as_bytes())
                .unwrap();
        }
        let kept = recent();
        assert_eq!(kept.len(), CAPACITY);
        assert!(kept.contains(&format!("line {}", CAPACITY + 2)));
        assert!(!kept.contains(&"line 0".to_string()));
    }
}
