//! The cache directory (`lgx.cache`, `LGX_CACHE`, else `lgx` beside the program's own): carriers are kept there between runs (`lgx_vk::pipeline`), and
//! compiled pipelines (`lgx_vk::store`), with early keys also what the title's programs became ([`super::translations`]).

use std::path::PathBuf;

/// `lgx.cache`: the directory of the layer's caches.
pub const CACHE_VAR: &str = "LGX_CACHE";

/// Compiled pipelines are kept in the cache directory (`lgx_vk::store`).
pub const STORE_VAR: &str = "LGX_PIPELINE_STORE";

/// Starts the store of compiled pipelines, where one is asked for.
pub fn keep_pipelines(dev: &lgx_vk::Device) {
    let early = super::translations::on();
    let Some(dir) = larp_core::switch::on(STORE_VAR).then(dir).flatten() else {
        if early {
            tracing::warn!("lgx: {} does nothing without {STORE_VAR} and a cache folder", super::translations::EARLY_KEYS);
        }
        return;
    };
    if early {
        match lgx_vk::store::keep_by_early_key(dev, &dir.join("pipelines")) {
            Ok(o) => {
                tracing::info!(links = o.links, pipelines = o.pipelines, mb = o.bytes >> 20, adds = o.writes, "lgx: compiled pipelines and what the title's programs became, kept on disk ({})", super::translations::EARLY_KEYS);
                for (name, bytes) in &o.others {
                    tracing::info!(name, mb = bytes >> 20, "lgx: another file in the pipelines' folder; it stays until you delete it");
                }
                return;
            }
            Err(e) => tracing::warn!("lgx: no store with early keys ({e}); the one without them is used"),
        }
    }
    match lgx_vk::store::keep_in(dev, &dir.join("pipelines")) {
        Ok(kept) => tracing::info!(kept, "lgx: compiled pipelines kept on disk ({STORE_VAR})"),
        Err(e) => tracing::warn!("lgx: no store of compiled pipelines: {e}"),
    }
}

static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The folder to use where `lgx.cache` names none; before the device is made.
pub fn use_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// The cache directory: `lgx.cache`'s, else the program's ([`use_dir`]).
pub fn dir() -> Option<PathBuf> {
    dir_from_env().or_else(|| DIR.get().cloned())
}

/// The cache directory from `lgx.cache`, if set.
fn dir_from_env() -> Option<PathBuf> {
    std::env::var_os(CACHE_VAR).filter(|p| !p.is_empty()).map(PathBuf::from)
}
