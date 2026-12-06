//! Optional hold of prewarmed graphics pipelines until their first live draw.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, OnceLock};

use super::host::HostPipeline;

const MAX_PIPELINES: usize = 256;
const COMMIT_FLOOR: u64 = 4 * 1024 * 1024 * 1024;

static LOST: AtomicBool = AtomicBool::new(false);
pub(super) static HITS: AtomicU64 = AtomicU64::new(0);
pub(super) static EVICTED: AtomicU64 = AtomicU64::new(0);
static RESERVE: LazyLock<Mutex<Reserve<HostPipeline>>> =
    LazyLock::new(|| Mutex::new(Reserve::new()));

pub(super) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("LARP_KEEP_DRAWN_PIPELINES").is_some_and(|v| v == "1"))
}

struct Reserve<T> {
    headroom: Option<u64>,
    pending: usize,
    entries: HashMap<String, T>,
}

impl<T> Reserve<T> {
    fn new() -> Self {
        Self {
            headroom: None,
            pending: 0,
            entries: HashMap::new(),
        }
    }

    fn allowed(&self) -> bool {
        self.headroom.is_some_and(|bytes| bytes >= COMMIT_FLOOR)
    }

    fn reserve(&mut self) -> bool {
        if !self.allowed() || self.entries.len() + self.pending >= MAX_PIPELINES {
            return false;
        }
        self.pending += 1;
        true
    }

    fn publish(&mut self, key: &str, value: T) -> Option<T> {
        self.pending -= 1;
        if self.allowed() {
            self.entries.insert(key.to_owned(), value)
        } else {
            Some(value)
        }
    }

    fn update(&mut self, headroom: Option<u64>) -> HashMap<String, T> {
        self.headroom = headroom;
        if self.allowed() {
            HashMap::new()
        } else {
            std::mem::take(&mut self.entries)
        }
    }
}

/// Counts a compile against the limit before making a resident copy.
pub(super) struct Slot(bool);

impl Slot {
    /// Consumes the reservation, returning the object when the reserve closed.
    pub(super) fn publish(mut self, key: &str, pipeline: HostPipeline) -> Option<HostPipeline> {
        let mut state = RESERVE.lock().unwrap_or_else(|e| e.into_inner());
        self.0 = false;
        if LOST.load(Relaxed) {
            state.pending -= 1;
            return Some(pipeline);
        }
        state.publish(key, pipeline)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if self.0 {
            RESERVE.lock().unwrap_or_else(|e| e.into_inner()).pending -= 1;
        }
    }
}

pub(super) fn reserve(key: &str) -> Option<Slot> {
    if !enabled()
        || LOST.load(Relaxed)
        || !super::used::history().is_some_and(|keys| keys.contains(key))
    {
        return None;
    }
    static FIRST: OnceLock<()> = OnceLock::new();
    FIRST.get_or_init(sweep);
    let mut state = RESERVE.lock().unwrap_or_else(|e| e.into_inner());
    state.reserve().then(|| Slot(true))
}

/// Removes a warm object before first bind. Once returned, the normal live
/// pipeline owner takes over, so eviction never touches a recorded PSO.
pub(super) fn take(key: &str) -> Option<HostPipeline> {
    if LOST.load(Relaxed) {
        return None;
    }
    let pipeline = RESERVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .remove(key)?;
    HITS.fetch_add(1, Relaxed);
    Some(pipeline)
}

pub(crate) fn device_lost() {
    if enabled() {
        LOST.store(true, Relaxed);
    }
}

/// Drops unused speculative PSOs outside the queue, reserve and recorder locks.
pub(super) fn sweep() {
    if !enabled() {
        return;
    }
    let headroom = if LOST.load(Relaxed) {
        None
    } else {
        commit_headroom()
    };
    let evicted = RESERVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .update(headroom);
    if !evicted.is_empty() {
        EVICTED.fetch_add(evicted.len() as u64, Relaxed);
        tracing::debug!(
            count = evicted.len(),
            ?headroom,
            "pipeline warm reserve cleared"
        );
    }
}

fn commit_headroom() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetPerformanceInfo, PERFORMANCE_INFORMATION,
    };
    let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
    let mut info = PERFORMANCE_INFORMATION {
        cb: size,
        ..Default::default()
    };
    // SAFETY: writable output of the exact size passed to the API.
    let sampled = unsafe { K32GetPerformanceInfo(&mut info, size) } != 0;
    (sampled && info.PageSize != 0 && info.CommitLimit != 0).then(|| {
        (info.CommitLimit.saturating_sub(info.CommitTotal) as u64)
            .saturating_mul(info.PageSize as u64)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_caps_in_flight_and_warm_objects_together() {
        let mut state = Reserve::new();
        assert!(!state.reserve());
        assert!(state.update(Some(COMMIT_FLOOR)).is_empty());
        for _ in 0..MAX_PIPELINES {
            assert!(state.reserve());
        }
        assert!(!state.reserve());
        assert_eq!(state.publish("warm", 1), None);
        assert!(!state.reserve());
        assert_eq!(state.entries.remove("warm"), Some(1));
        assert!(state.reserve());
    }

    #[test]
    fn pressure_evicts_unused_objects_and_blocks_late_publication() {
        let mut state = Reserve::new();
        state.update(Some(COMMIT_FLOOR + 1));
        assert!(state.reserve());
        assert_eq!(state.publish("warm", 1), None);
        assert!(state.reserve());
        assert_eq!(state.update(Some(COMMIT_FLOOR - 1)).remove("warm"), Some(1));
        assert!(!state.reserve());
        assert_eq!(state.publish("driver finished under pressure", 2), Some(2));
        assert!(state.entries.is_empty());
        state.update(Some(COMMIT_FLOOR));
        assert!(state.reserve());
        assert_eq!(state.publish("warm again", 3), None);
        assert_eq!(state.update(None).remove("warm again"), Some(3));
    }
}
