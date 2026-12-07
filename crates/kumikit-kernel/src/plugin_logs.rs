//! Recent log lines per plugin, kept in memory for `plugin.logs` and `kumikit plugin logs`
//! (`docs/spec/04-plugin-host.md#logs`, ADR 0049).
//!
//! A plugin's buffer is created by its first line, so a plugin that never logs costs
//! nothing. Each buffer keeps at most [`MAX_LINES`] lines and [`MAX_BYTES`] bytes of text,
//! dropping the oldest first. Lines are redacted ([`crate::redact`]) when they are stored,
//! and again when they are read, for values remembered in between. Nothing is written to
//! disk: the buffers end with the core process.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

pub use kumikit_protocol::methods::LogLevel;

/// Most lines kept per plugin.
pub const MAX_LINES: usize = 200;

/// Most bytes of message text kept per plugin.
pub const MAX_BYTES: usize = 64 * 1024;

/// One kept line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// When it was written (RFC 3339).
    pub time: String,
    /// Its level.
    pub level: LogLevel,
    /// The redacted text.
    pub message: String,
}

#[derive(Debug, Default)]
struct Buffer {
    lines: VecDeque<LogLine>,
    bytes: usize,
    /// Lines were dropped to stay within the bounds.
    truncated: bool,
}

/// Every plugin's buffer.
#[derive(Debug, Default)]
pub struct PluginLogs {
    buffers: Mutex<HashMap<String, Buffer>>,
}

impl PluginLogs {
    /// Adds a line to `plugin`'s buffer, dropping the oldest lines past the bounds. A
    /// message longer than [`MAX_BYTES`] is cut to fit.
    pub fn push(&self, plugin: &str, time: String, level: LogLevel, message: &str) {
        let mut message = crate::redact::redact(message).into_owned();
        if message.len() > MAX_BYTES {
            let mut end = MAX_BYTES;
            while !message.is_char_boundary(end) {
                end -= 1;
            }
            message.truncate(end);
        }
        let mut buffers = crate::kernel::lock(&self.buffers);
        let b = buffers.entry(plugin.to_owned()).or_default();
        b.bytes += message.len();
        b.lines.push_back(LogLine {
            time,
            level,
            message,
        });
        while b.lines.len() > MAX_LINES || b.bytes > MAX_BYTES {
            let Some(old) = b.lines.pop_front() else {
                break;
            };
            b.bytes -= old.message.len();
            b.truncated = true;
        }
    }

    /// The newest `limit` lines (all when `None`), oldest first, and whether older lines
    /// are missing (dropped from the buffer, or left out by `limit`).
    pub fn read(&self, plugin: &str, limit: Option<usize>) -> (Vec<LogLine>, bool) {
        let buffers = crate::kernel::lock(&self.buffers);
        let Some(b) = buffers.get(plugin) else {
            return (Vec::new(), false);
        };
        let skip = limit.map_or(0, |n| b.lines.len().saturating_sub(n));
        let lines = b
            .lines
            .iter()
            .skip(skip)
            .map(|l| LogLine {
                message: crate::redact::redact(&l.message).into_owned(),
                ..l.clone()
            })
            .collect();
        (lines, b.truncated || skip > 0)
    }

    /// Drops a plugin's buffer (when it is removed).
    pub fn clear(&self, plugin: &str) {
        crate::kernel::lock(&self.buffers).remove(plugin);
    }

    /// How many plugins have a buffer now.
    pub fn buffers(&self) -> usize {
        crate::kernel::lock(&self.buffers).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(logs: &PluginLogs, plugin: &str, message: &str) {
        logs.push(plugin, "t".into(), LogLevel::Info, message);
    }

    #[test]
    fn buffers_are_made_by_the_first_line() {
        let logs = PluginLogs::default();
        assert_eq!(logs.buffers(), 0);
        assert_eq!(logs.read("acme.a", None), (Vec::new(), false));
        assert_eq!(logs.buffers(), 0, "reading makes no buffer");
        push(&logs, "acme.a", "hello");
        assert_eq!(logs.buffers(), 1);
        logs.clear("acme.a");
        assert_eq!(logs.buffers(), 0);
    }

    #[test]
    fn keeps_at_most_max_lines_newest_last() {
        let logs = PluginLogs::default();
        for i in 0..MAX_LINES + 5 {
            push(&logs, "acme.a", &format!("line {i}"));
        }
        let (lines, truncated) = logs.read("acme.a", None);
        assert_eq!(lines.len(), MAX_LINES);
        assert!(truncated);
        assert_eq!(lines[0].message, "line 5");
        assert_eq!(
            lines.last().unwrap().message,
            format!("line {}", MAX_LINES + 4)
        );
        let (last, truncated) = logs.read("acme.a", Some(2));
        assert_eq!(last.len(), 2);
        assert!(truncated);
        assert_eq!(last[1].message, format!("line {}", MAX_LINES + 4));
    }

    #[test]
    fn keeps_at_most_max_bytes() {
        let logs = PluginLogs::default();
        let big = "x".repeat(MAX_BYTES / 4 + 1);
        for _ in 0..4 {
            push(&logs, "acme.a", &big);
        }
        let (lines, truncated) = logs.read("acme.a", None);
        assert_eq!(lines.len(), 3, "the fourth would pass the byte bound");
        assert!(truncated);
        push(&logs, "acme.b", &"é".repeat(MAX_BYTES));
        let (lines, _) = logs.read("acme.b", None);
        assert!(lines[0].message.len() <= MAX_BYTES);
    }

    #[test]
    fn secret_values_are_redacted() {
        crate::redact::remember(["plugin-logs-secret-123"]);
        let logs = PluginLogs::default();
        push(&logs, "acme.a", "token plugin-logs-secret-123 sent");
        let (lines, _) = logs.read("acme.a", None);
        assert_eq!(lines[0].message, "token [secret] sent");
    }

    #[test]
    fn plugins_do_not_see_each_others_lines() {
        let logs = PluginLogs::default();
        push(&logs, "acme.a", "a");
        push(&logs, "acme.b", "b");
        let (lines, _) = logs.read("acme.a", None);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].message, "a");
    }
}
