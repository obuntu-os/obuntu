//! Reader for `obuntu-ai threads watch --jsonl`: one `{thread_id, event}` per
//! line. Blank lines are skipped; a malformed line is reported, never fatal,
//! so one bad write from the backend can't kill the live view.

use std::io::BufRead;

use crate::model::WatchLine;

#[derive(Debug, Clone, PartialEq)]
pub enum StreamItem {
    Line(WatchLine),
    /// A line that wasn't valid JSON or lacked a thread id (kept for logs).
    Bad(String),
}

pub fn parse_watch_line(line: &str) -> Option<StreamItem> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    match serde_json::from_str::<WatchLine>(t) {
        Ok(w) if !w.thread_id.is_empty() => Some(StreamItem::Line(w)),
        Ok(_) => Some(StreamItem::Bad(format!("no thread_id: {}", truncate(t, 200)))),
        Err(e) => Some(StreamItem::Bad(format!("{e}: {}", truncate(t, 200)))),
    }
}

fn truncate(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Iterator over a JSONL stream. Ends at EOF or on a read error.
pub struct WatchReader<R: BufRead> {
    inner: R,
    buf: String,
}

impl<R: BufRead> WatchReader<R> {
    pub fn new(inner: R) -> Self {
        WatchReader { inner, buf: String::new() }
    }
}

impl<R: BufRead> Iterator for WatchReader<R> {
    type Item = StreamItem;
    fn next(&mut self) -> Option<StreamItem> {
        loop {
            self.buf.clear();
            match self.inner.read_line(&mut self.buf) {
                Ok(0) | Err(_) => return None,
                Ok(_) => {
                    if let Some(item) = parse_watch_line(&self.buf) {
                        return Some(item);
                    }
                }
            }
        }
    }
}
