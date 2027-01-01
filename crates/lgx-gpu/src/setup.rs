//! What device creation installs before the title makes any list: the pipeline translator hook (title programs are
//! parsed at pipeline creation for [`crate::pso::table`]) and the caption. Title memory, descriptors and pipelines
//! live on the host ([`crate::host::Host`], made before the title runs). Without a card nothing is installed and
//! draws are skipped.

use std::sync::OnceLock;

use crate::host::Host;

/// The installed layer state.
pub struct Layer {
    pub host: &'static Host,
}

static LAYER: OnceLock<Option<&'static Layer>> = OnceLock::new();

/// Installs the layer on the host, once; what was installed (`None` without a card, logged).
pub fn install() -> Option<&'static Layer> {
    *LAYER.get_or_init(|| {
        let host = match Host::get_or_create() {
            Ok(h) => h,
            Err(e) => {
                tracing::error!("lgx: layer not installed: {e}");
                return None;
            }
        };
        crate::pso::template::use_translator(crate::pso::table::programs());
        crate::caption::start();
        tracing::info!(adapter = %host.caps.adapter_name, "lgx: layer installed (Vulkan)");
        Some(&*Box::leak(Box::new(Layer { host })))
    })
}

/// The installed layer, if [`install`] made one.
pub fn layer() -> Option<&'static Layer> {
    LAYER.get().copied().flatten()
}
