//! Opt-in speculative prebuild restricted to pipelines requested in earlier runs.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const FILE: &str = "used-pipelines-v1.txt";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

static FRESH: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("LARP_PIPELINE_PREBUILD").is_some_and(|v| v == "used"))
}

pub(super) fn previous() -> Option<&'static HashSet<String>> {
    if enabled() { history() } else { None }
}

fn recording() -> bool {
    static RECORD_USED: OnceLock<bool> = OnceLock::new();
    enabled() || super::retained::enabled()
        || *RECORD_USED.get_or_init(|| std::env::var_os("LARP_PIPELINE_RECORD_USED").is_some_and(|v| v == "1"))
}

pub(super) fn history() -> Option<&'static HashSet<String>> {
    static PREVIOUS: OnceLock<HashSet<String>> = OnceLock::new();
    let dir = super::blobs::dir().filter(|_| recording())?;
    let keys = PREVIOUS.get_or_init(|| {
        let keys = read(dir).unwrap_or_else(|error| {
            tracing::warn!(%error, "pipeline prebuild: previous use could not be read");
            HashSet::new()
        });
        tracing::info!(
            known = keys.len(),
            "pipelines: prior-use history loaded"
        );
        keys
    });
    // Run normal warmup once to gather a baseline if the manifest is missing.
    (!keys.is_empty()).then_some(keys)
}

pub(super) fn note(key: &str) {
    if recording()
        && super::blobs::dir().is_some()
        && history().is_none_or(|keys| !keys.contains(key))
    {
        FRESH
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(key.to_owned());
    }
}

pub(super) fn waiting() -> bool {
    recording() && !FRESH.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

pub(super) fn save() {
    let Some(dir) = super::blobs::dir().filter(|_| recording()) else {
        return;
    };
    let mut fresh = FRESH.lock().unwrap_or_else(|e| e.into_inner());
    let keys = std::mem::take(&mut *fresh);
    drop(fresh);
    if !keys.is_empty()
        && let Err(error) = merge(dir, &keys)
    {
        tracing::warn!(%error, "pipeline prebuild: prior use could not be saved");
        FRESH.lock().unwrap_or_else(|e| e.into_inner()).extend(keys);
    }
}

/// Reads the persisted history without consulting the live recording and prebuild flags.
pub(super) fn read(dir: &Path) -> io::Result<HashSet<String>> {
    let file = match fs::File::open(dir.join(FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BYTES || (!text.is_empty() && !text.ends_with('\n')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized or incomplete pipeline manifest",
        ));
    }
    let mut keys = HashSet::new();
    for line in text.lines() {
        if line.len() != 32
            || !line
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid pipeline manifest key",
            ));
        }
        keys.insert(line.to_owned());
    }
    Ok(keys)
}

fn merge(dir: &Path, fresh: &[String]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    // Lock the sidecar so concurrent runs can merge without replacing each other's keys.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("used-pipelines-v1.lock"))?;
    // If another process is publishing, retry on the next regular cache save.
    lock.try_lock().map_err(io::Error::from)?;
    let mut keys = read(dir)?;
    keys.extend(fresh.iter().cloned());
    if keys.len() as u64 * 33 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "pipeline manifest is full",
        ));
    }
    let mut keys: Vec<_> = keys.into_iter().collect();
    keys.sort_unstable();
    let tmp = dir.join(format!("{FILE}.{}.tmp", std::process::id()));
    let saved = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(keys.join("\n").as_bytes())?;
        file.write_all(b"\n")?;
        drop(file);
        fs::rename(&tmp, dir.join(FILE))
    })();
    if saved.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    saved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_previous_use_and_ignores_interrupted_generation() {
        let dir = std::env::temp_dir().join(format!("larp-used-pipelines-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let a = "0123456789abcdef0123456789abcdef".to_owned();
        let b = "fedcba9876543210fedcba9876543210".to_owned();
        assert!(read(&dir).unwrap().is_empty());
        merge(&dir, &[a.clone()]).unwrap();
        fs::write(dir.join(format!("{FILE}.interrupted.tmp")), b"partial").unwrap();
        assert_eq!(read(&dir).unwrap(), HashSet::from([a.clone()]));
        merge(&dir, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(read(&dir).unwrap(), HashSet::from([a, b]));
        fs::write(dir.join(FILE), b"incomplete").unwrap();
        assert!(read(&dir).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
