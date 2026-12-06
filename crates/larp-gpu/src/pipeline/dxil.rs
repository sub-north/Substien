//! DXIL for a regenerable graphics stage, owned by its build while in use.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};

static RELOADED: AtomicU64 = AtomicU64::new(0);

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("SUBSTIEN_DROP_DXIL").is_ok_and(|v| v.trim() == "1"))
}

#[cfg(feature = "diagnostics")]
pub(super) fn reloads() -> u64 {
    RELOADED.load(Relaxed)
}

pub(super) enum Bytes<'a> {
    Retained(&'a [u8]),
    Leased(Arc<Payload>),
}

impl AsRef<[u8]> for Bytes<'_> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Retained(bytes) => bytes,
            Self::Leased(payload) => &payload.bytes,
        }
    }
}

pub(super) struct Payload {
    bytes: Vec<u8>,
    kept: &'static AtomicU64,
}

impl Payload {
    fn new(bytes: Vec<u8>, kept: &'static AtomicU64) -> Arc<Self> {
        kept.fetch_add(bytes.len() as u64, Relaxed);
        Arc::new(Self { bytes, kept })
    }
}

impl Drop for Payload {
    fn drop(&mut self) {
        self.kept.fetch_sub(self.bytes.len() as u64, Relaxed);
    }
}

enum State {
    Initial(Arc<Payload>),
    Shared(Weak<Payload>),
}

pub(super) struct Slot {
    state: Mutex<State>,
    digest: blake3::Hash,
    kept: &'static AtomicU64,
}

impl Slot {
    pub(super) fn new(bytes: Vec<u8>, kept: &'static AtomicU64) -> Self {
        let digest = blake3::hash(&bytes);
        Self { state: Mutex::new(State::Initial(Payload::new(bytes, kept))), digest, kept }
    }

    pub(super) fn acquire(
        &self,
        load: impl FnOnce(blake3::Hash) -> Result<Vec<u8>, String>,
    ) -> Result<Arc<Payload>, String> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = match &*state {
            State::Initial(initial) => initial.clone(),
            State::Shared(weak) => {
                if let Some(alive) = weak.upgrade() {
                    return Ok(alive);
                }
                let bytes = load(self.digest)?;
                if blake3::hash(&bytes) != self.digest {
                    return Err("regenerated shader DXIL differs from the original".to_owned());
                }
                RELOADED.fetch_add(1, Relaxed);
                Payload::new(bytes, self.kept)
            }
        };
        *state = State::Shared(Arc::downgrade(&bytes));
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_builds_share_dxil_and_the_last_build_lets_it_go() {
        static KEPT: AtomicU64 = AtomicU64::new(0);
        let slot = Slot::new(vec![7, 5], &KEPT);
        let first = slot.acquire(|_| unreachable!()).unwrap();
        std::thread::scope(|scope| {
            let next = scope.spawn(|| slot.acquire(|_| unreachable!()).unwrap()).join().unwrap();
            assert!(Arc::ptr_eq(&first, &next));
            assert_eq!(KEPT.load(Relaxed), 2);
        });
        drop(first);
        assert_eq!(KEPT.load(Relaxed), 0);

        let again = slot.acquire(|digest| {
            assert_eq!(digest, blake3::hash(&[7, 5]));
            Ok(vec![7, 5])
        }).unwrap();
        let next = slot.acquire(|_| unreachable!()).unwrap();
        assert!(Arc::ptr_eq(&again, &next));
        drop((again, next));
        assert_eq!(KEPT.load(Relaxed), 0);
    }

    #[test]
    fn changed_or_failed_reloads_leave_the_slot_available_for_a_valid_retry() {
        static KEPT: AtomicU64 = AtomicU64::new(0);
        let slot = Slot::new(vec![1, 2, 3], &KEPT);
        drop(slot.acquire(|_| unreachable!()).unwrap());
        assert!(slot.acquire(|_| Err("cache unavailable".to_owned())).is_err());
        assert!(slot.acquire(|_| Ok(vec![1, 2, 4])).is_err());
        assert_eq!(KEPT.load(Relaxed), 0);
        let reloaded = slot.acquire(|_| Ok(vec![1, 2, 3])).unwrap();
        assert_eq!(reloaded.bytes, [1, 2, 3]);
    }
}
