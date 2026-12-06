//! Live host-memory charges grouped by the code that originally took them.

use std::collections::HashMap;
use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use super::{EVERY, Place, Pool};

const CAPACITY: usize = 256;
const OVERFLOW: usize = CAPACITY + 1;
const SHOWN: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    at: &'static Location<'static>,
    pool: Pool,
    place: Place,
}

#[derive(Default)]
struct Registry {
    by_key: HashMap<Key, usize>,
    keys: Vec<Key>,
}

struct Total {
    bytes: AtomicU64,
    allocations: AtomicU64,
}

impl Total {
    const fn new() -> Self {
        Self { bytes: AtomicU64::new(0), allocations: AtomicU64::new(0) }
    }
}

struct Ledger {
    registry: Mutex<Option<Registry>>,
    all: [Total; CAPACITY + 2],
}

impl Ledger {
    const fn new() -> Self {
        Self { registry: Mutex::new(None), all: [const { Total::new() }; CAPACITY + 2] }
    }

    fn charge(&self, key: Key, bytes: u64) -> Site {
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        let registry = registry.get_or_insert_with(Registry::default);
        let index = if let Some(&index) = registry.by_key.get(&key) {
            index
        } else if registry.keys.len() == CAPACITY {
            OVERFLOW
        } else {
            registry.keys.push(key);
            let index = registry.keys.len();
            registry.by_key.insert(key, index);
            index
        };
        self.all[index].allocations.fetch_add(1, Relaxed);
        self.all[index].bytes.fetch_add(bytes, Relaxed);
        Site(index as u16)
    }

    fn release(&self, site: &Site, bytes: u64) {
        if site.0 != 0 {
            let total = &self.all[site.0 as usize];
            total.bytes.fetch_sub(bytes, Relaxed);
            total.allocations.fetch_sub(1, Relaxed);
        }
    }

    fn live(&self) -> Vec<Row> {
        let registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        let Some(registry) = registry.as_ref() else { return Vec::new() };
        let mut rows: Vec<_> = registry.keys.iter().enumerate()
            .map(|(i, key)| (i + 1, Some(*key)))
            .chain([(OVERFLOW, None)])
            .filter_map(|(i, key)| {
                let bytes = self.all[i].bytes.load(Relaxed);
                (bytes != 0).then(|| Row { key, bytes, allocations: self.all[i].allocations.load(Relaxed) })
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.bytes));
        rows
    }
}

struct Row {
    key: Option<Key>,
    bytes: u64,
    allocations: u64,
}

/// An index kept beside a live host object's existing ledger tag.
pub(crate) struct Site(u16);

static LEDGER: Ledger = Ledger::new();

fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("SUBSTIEN_MEMORY_SITES").is_ok_and(|v| v.trim() == "1"))
}

impl Site {
    pub(super) fn charge(at: &'static Location<'static>, pool: Pool, place: Place, bytes: u64) -> Self {
        if enabled() { LEDGER.charge(Key { at, pool, place }, bytes) } else { Self(0) }
    }

    pub(super) fn release(&self, bytes: u64) {
        LEDGER.release(self, bytes);
    }
}

pub(super) fn periodic() {
    if !enabled() {
        return;
    }
    static START: OnceLock<Instant> = OnceLock::new();
    static WINDOW: AtomicU64 = AtomicU64::new(0);
    let window = START.get_or_init(Instant::now).elapsed().as_secs() / EVERY.as_secs();
    if WINDOW.fetch_max(window, Relaxed) < window {
        report("periodic");
    }
}

pub(super) fn report(reason: &'static str) {
    if !enabled() {
        return;
    }
    let rows = LEDGER.live();
    let live_bytes: u64 = rows.iter().map(|row| row.bytes).sum();
    let top = rows.iter().take(SHOWN).map(|row| {
        let place = row.key.map_or_else(
            || "other tracked sites".to_owned(),
            |key| format!(
                "{} {:?} {}:{}:{}", key.pool.name(), key.place, key.at.file(), key.at.line(), key.at.column(),
            ),
        );
        format!("{place} {} B ({} allocations)", row.bytes, row.allocations)
    }).collect::<Vec<_>>().join(", ");
    tracing::info!(reason, live_bytes, live_site_rows = rows.len(), sites = %top, "tracked host memory by allocation site");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn charge(ledger: &Ledger, pool: Pool, place: Place, bytes: u64) -> Site {
        ledger.charge(Key { at: Location::caller(), pool, place }, bytes)
    }

    #[test]
    fn memory_sites_keep_the_original_charge_across_threads() {
        let ledger = Ledger::new();
        let primary = Key { at: Location::caller(), pool: Pool::Textures, place: Place::Card };
        let a = ledger.charge(primary, 3_000);
        let b = ledger.charge(primary, 1_000);
        let c = charge(&ledger, Pool::Upload, Place::Pc, 300);
        let rows = ledger.live();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, Some(primary));
        assert_eq!((rows[0].bytes, rows[0].allocations), (4_000, 2));
        assert_eq!((rows[1].bytes, rows[1].allocations), (300, 1));

        std::thread::scope(|thread| {
            thread.spawn(|| ledger.release(&a, 3_000)).join().unwrap();
        });
        let rows = ledger.live();
        assert_eq!(rows[0].key, Some(primary));
        assert_eq!((rows[0].bytes, rows[0].allocations), (1_000, 1));
        ledger.release(&b, 1_000);
        ledger.release(&c, 300);
        ledger.release(&Site(0), 100);
        assert!(ledger.live().is_empty());
    }

    #[test]
    #[ignore = "requires D3D12 hardware and SUBSTIEN_MEMORY_SITES=1"]
    fn memory_sites_follow_host_resource_lifetimes() {
        assert!(enabled(), "set SUBSTIEN_MEMORY_SITES=1 before running this test");
        let host = crate::host::host().expect("D3D12 device");
        let committed_line = line!() + 1;
        let committed = host.uav_buffer(Pool::Diagnostics, 64 << 10).expect("committed buffer");
        let piece_line = line!() + 1;
        let (piece, _) = host.upload_buffer(Pool::Diagnostics, 64 << 10).expect("upload buffer");
        let bytes = |line| LEDGER.live().into_iter().find(|row| {
            row.key.is_some_and(|key| key.at.file() == file!() && key.at.line() == line)
        }).map_or(0, |row| row.bytes);
        assert_eq!(bytes(committed_line), 64 << 10);
        assert_eq!(bytes(piece_line), 64 << 10);

        let last = committed.clone();
        drop(committed);
        assert_eq!(bytes(committed_line), 64 << 10);
        drop(last);
        drop(piece);
        assert_eq!(bytes(committed_line), 0);
        assert_eq!(bytes(piece_line), 0);
    }
}
