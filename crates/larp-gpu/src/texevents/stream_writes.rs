//! Serialize CPU snapshots with overlapping DirectStorage writes.

use std::ops::Range;
use std::sync::{Condvar, Mutex, OnceLock};

static SPANS: Spans = Spans { inner: Mutex::new((0, Vec::new())), changed: Condvar::new() };

#[derive(Default)]
struct Spans {
    inner: Mutex<(u64, Vec<Span>)>,
    changed: Condvar,
}

struct Span {
    id: u64,
    ranges: Vec<Range<usize>>,
    writing: bool,
    active: bool,
}

impl Spans {
    fn hold(&self, ranges: Vec<Range<usize>>, writing: bool) -> Hold<'_> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.0 += 1;
        let id = inner.0;
        inner.1.push(Span { id, ranges, writing, active: false });
        loop {
            let own = inner.1.iter().find(|s| s.id == id).unwrap();
            let blocked = inner.1.iter().any(|other| {
                other.id != id
                    && (own.writing || other.writing)
                    && (other.active || other.writing && other.id < id)
                    && own.ranges.iter().any(|r| {
                        other.ranges.iter().any(|s| r.start < s.end && s.start < r.end)
                    })
            });
            if !blocked {
                inner.1.iter_mut().find(|s| s.id == id).unwrap().active = true;
                return Hold(self, id);
            }
            inner = self.changed.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }
}

pub struct Hold<'a>(&'a Spans, u64);

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        let mut inner = self.0.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.1.retain(|s| s.id != self.1);
        self.0.changed.notify_all();
    }
}

fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("SUBSTIEN_GUARD_STREAMED_READS").is_ok_and(|v| v.trim() == "1"))
}

fn range(at: usize, len: usize) -> Range<usize> {
    // The pager's CPU and GPU windows alias the same streaming pages.
    let at = crate::streamed::alias(at).unwrap_or(at);
    at..at.saturating_add(len)
}

/// Held only while DirectStorage is copying or decoding CPU bytes.
pub fn writing(at: usize, len: usize) -> Option<Hold<'static>> {
    (len != 0 && enabled()).then(|| SPANS.hold(vec![range(at, len)], true))
}

pub(super) fn reading(address: usize, runs: &[(u64, u64)]) -> Option<Hold<'static>> {
    (!runs.is_empty() && enabled()).then(|| {
        let ranges = runs.iter().filter(|&&(_, len)| len != 0).map(|&(at, len)| {
            range(address.saturating_add(at as usize), len as usize)
        }).collect();
        SPANS.hold(ranges, false)
    })
}

#[cfg(test)]
mod tests {
    use super::Spans;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn overlapping_snapshot_waits_for_write_but_disjoint_snapshot_does_not() {
        let spans = Spans::default();
        std::thread::scope(|s| {
            let write = spans.hold(vec![10..30], true);
            let (sent, recv) = mpsc::channel();
            let (started, ready) = mpsc::channel();
            let spans = &spans;
            s.spawn(move || {
                let disjoint = spans.hold(vec![30..40], false);
                started.send(()).unwrap();
                let overlapping = spans.hold(vec![0..11, 50..70], false);
                sent.send(()).unwrap();
                drop((disjoint, overlapping));
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(recv.recv_timeout(Duration::from_millis(50)).is_err());
            drop(write);
            recv.recv_timeout(Duration::from_secs(5)).unwrap();
        });
    }
}
