//! Disk warmup through the same host pipeline path used during Run.

use std::path::Path;

use anyhow::{Context, Result, ensure};

use super::{blobs, created, host::HostPipeline, make::quad_key, used};

#[derive(Debug, Default)]
pub struct WarmupReport {
    pub requested: usize,
    pub attempted: usize,
    pub ready: usize,
    pub blob_hits: u64,
    pub compiled: u64,
    pub saved: u64,
    pub blobs_unavailable: u64,
    pub write_failed: u64,
}

/// Warms the past-use subset from this cache. The caller must validate the
/// configured output paths as in Run. Does not start the title or modify the
/// prior-use records and catalogues.
pub fn warm_used(cache_dir: &Path) -> Result<WarmupReport> {
    let dir = cache_dir.join("pipelines");
    let mut keys = used::read(&dir).context("reading recorded pipeline use")?;
    let mut report = WarmupReport {
        requested: keys.len(),
        ..Default::default()
    };
    if keys.is_empty() {
        return Ok(report);
    }
    let (records, catalogue) =
        created::read_recipes(&dir).context("reading stored pipeline recipes")?;
    ensure!(
        catalogue != created::WarmupCatalogue::Unrecognized,
        "unrecognized pipeline recipe catalogue"
    );
    let bytes = created::read_containers(&dir).context("reading stored pipeline shaders")?;
    let mut stored = created::ListedShaders::new(&bytes);
    let mut device = None;
    let mut removed = None;
    let before = blobs::warm_counts();

    for recipe in records {
        let key = recipe.key();
        let [base, quad] = select(&mut keys, &key);
        if !base && !quad {
            continue;
        }
        let shaders: Option<Vec<_>> = recipe
            .shaders
            .iter()
            .map(|(stage, hash)| stored.resolve(stage, hash))
            .collect();
        let Some(shaders) = shaders else { continue };
        if shaders.is_empty() || super::skipped_shader(&shaders).is_some() {
            continue;
        }
        let graphics = recipe.graphics();
        if device.is_none() {
            ensure!(
                !crate::host::on_wine(),
                "standalone warmup requires native Windows"
            );
            crate::shader_replace::open().map_err(anyhow::Error::msg)?;
            super::use_pipeline_cache(dir.clone());
            ensure!(blobs::dir() == Some(&dir), "another pipeline cache is already active");
            let host = crate::host::host().context("D3D12 host device unavailable")?;
            blobs::warm_scope()?;
            crate::shader_cache::use_shader_cache(cache_dir.join("shaders"));
            device = Some(&host.device);
        }
        for (quad, selected) in [(false, base), (true, quad)] {
            if !selected {
                continue;
            }
            report.attempted += 1;
            if HostPipeline::new(&shaders, graphics.as_deref(), quad).is_some() {
                report.ready += 1;
            } else if let Some(device) = device {
                // SAFETY: a live D3D12 device, with no output parameters.
                if let Err(error) = unsafe { device.GetDeviceRemovedReason() } {
                    removed = Some(error);
                    break;
                }
            }
            if report.attempted.is_multiple_of(64) {
                // Bound the backlog on a cold cache and publish progress even
                // when translation and driver compilation take several seconds.
                blobs::flush_warm()?;
                tracing::info!(
                    attempted = report.attempted,
                    ready = report.ready,
                    requested = report.requested,
                    "pipeline warmup"
                );
            }
        }
        if removed.is_some() || keys.is_empty() {
            break;
        }
    }

    if device.is_some() {
        blobs::flush_warm()?;
    }
    if let Some(error) = removed {
        return Err(error).context("D3D12 device removed during warmup");
    }
    let after = blobs::warm_counts();
    report.blob_hits = after.loaded - before.loaded;
    report.compiled = after.compiled - before.compiled;
    report.saved = after.written - before.written;
    report.write_failed = after.write_failed - before.write_failed;
    report.blobs_unavailable = after.blob_failed - before.blob_failed;
    Ok(report)
}

fn select(keys: &mut std::collections::HashSet<String>, key: &str) -> [bool; 2] {
    [keys.remove(key), keys.remove(&quad_key(key))]
}

#[cfg(test)]
#[path = "../../../larp-shader/tests/page_boundaries/page_boundary_input.rs"]
mod compute_fixture;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_use_selects_exact_base_and_quad_keys_once() {
        let mut used = ["base".to_owned(), quad_key("only quad")]
            .into_iter()
            .collect();
        assert_eq!(select(&mut used, "unseen"), [false, false]);
        assert_eq!(select(&mut used, "base"), [true, false]);
        assert_eq!(select(&mut used, "base"), [false, false]);
        assert_eq!(select(&mut used, "only quad"), [false, true]);
        assert!(used.is_empty());
    }

    #[test]
    #[ignore = "requires native D3D12 with persistent adapter identity and LARP_SHADER_REPLACE"]
    fn native_driver_warmup_persists_and_reuses_a_synthetic_compute_blob() {
        use std::fs;
        use std::time::SystemTime;

        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("larp-native-warm-{}-{nonce}", std::process::id()));
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let cache = Scratch(root);
        let pipelines = cache.0.join("pipelines");
        fs::create_dir_all(&pipelines).unwrap();
        let code = compute_fixture::boundary_container(&[0xbf81_0000], 4, 4 << 1, [1, 1, 1]);
        let key = created::synthetic_compute_recipe(&pipelines, &code).unwrap();
        let history = format!("{key}\n");
        let used_file = pipelines.join("used-pipelines-v1.txt");
        fs::write(&used_file, &history).unwrap();
        let inputs: Vec<_> = [
            "created-pipelines.bin",
            "created-shaders.bin",
            "used-pipelines-v1.txt",
        ]
        .map(|name| pipelines.join(name))
        .into_iter()
        .map(|path| (fs::read(&path).unwrap(), path))
        .collect();

        let cold = warm_used(&cache.0).unwrap();
        assert_eq!(
            (cold.requested, cold.attempted, cold.ready),
            (1, 1, 1),
            "{cold:?}"
        );
        assert_eq!(
            (cold.compiled, cold.saved, cold.blob_hits),
            (1, 1, 0),
            "{cold:?}"
        );
        let warm = warm_used(&cache.0).unwrap();
        assert_eq!(
            (warm.requested, warm.attempted, warm.ready),
            (1, 1, 1),
            "{warm:?}"
        );
        assert_eq!(
            (warm.compiled, warm.saved, warm.blob_hits),
            (0, 0, 1),
            "{warm:?}"
        );
        for (bytes, path) in inputs {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }

    #[test]
    fn empty_history_does_not_create_the_cache() {
        let name = format!(
            "larp-warm-empty-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        let absent = std::env::temp_dir().join(name);
        assert!(!absent.exists());
        assert_eq!(warm_used(&absent).unwrap().requested, 0);
        assert!(!absent.exists());
    }
}
