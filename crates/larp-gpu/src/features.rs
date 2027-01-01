use crate::caps::*;
use windows::Win32::Graphics::Direct3D12::*;
/// The host-dependent features chosen here, from [`Caps`] and their switches.
#[derive(Clone, Debug)]
pub(crate) struct Features {
    /// Buffers in card memory the CPU maps (GPU upload heaps,
    /// `LARP_GPU_UPLOAD_HEAPS`): the lists' scratch chunks, the mapped
    /// windows of title memory, the page directory of title memory by
    /// address, the descriptor heaps' tables, and the fed graphics heap
    /// with [`Features::fed_mapped`]. Off: each is in upload memory or fed
    /// by copies.
    pub(crate) gpu_upload: Resolved,
    /// The title's graphics heap fed straight into card memory the CPU maps
    /// (`LARP_FED_MAPPED`, `crate::perf_flags::fed_mapped`).
    pub(crate) fed_mapped: Resolved,
    /// Its switch: where it is not `0` the fed heap asks for such memory,
    /// and a host without it says so (`host buffers:`).
    pub(crate) fed_mapped_asked: bool,
    /// The sun's shadow cascades share their pipelines, the depth bias set at the bind
    /// (`LARP_DYNAMIC_DEPTH_BIAS`, `crate::pipeline::dynbias`).
    pub(crate) dynamic_depth_bias: Resolved,
}

impl Features {
    pub(crate) fn choose(caps: &Caps) -> Features {
        // By the host unless switched (`0` or `1`): taken where it has such heaps, the copies through the copy
        // queue elsewhere.
        let bias = Switch::from_env_or("LARP_DYNAMIC_DEPTH_BIAS", Switch::Auto);
        Self::choose_with(caps, Switch::from_env_or("LARP_GPU_UPLOAD_HEAPS", Switch::Auto), crate::perf_flags::fed_mapped(), bias)
    }

    /// [`Features::choose`] with the switches given.
    fn choose_with(caps: &Caps, upload: Switch, fed: Switch, bias: Switch) -> Features {
        let gpu_upload = resolve("LARP_GPU_UPLOAD_HEAPS", upload, caps.gpu_upload_heaps, "GPU upload heaps");
        let fed_mapped = resolve("LARP_FED_MAPPED", fed, gpu_upload.on, "GPU upload heaps in use (LARP_GPU_UPLOAD_HEAPS)");
        let dynamic_depth_bias = resolve("LARP_DYNAMIC_DEPTH_BIAS", bias, caps.dynamic_depth_bias, "dynamic depth bias");
        Features { gpu_upload, fed_mapped, fed_mapped_asked: fed != Switch::Off, dynamic_depth_bias }
    }

    /// Tries on `device` what it says it can and players' systems may refuse: refused, it is off.
    pub(crate) fn tried(mut self, device: &ID3D12Device) -> Features {
        let bias = &mut self.dynamic_depth_bias;
        if bias.on
            && let Err(e) = crate::pipeline::dynbias::probe(device)
        {
            *bias = Resolved { on: false, why: format!("off: the host says it can, but refused a pipeline with it ({e})") };
        }
        self
    }

    /// Says each feature, one `host feature:` line each.
    pub(crate) fn say(&self) {
        said_resolved("buffers in card memory the CPU maps (LARP_GPU_UPLOAD_HEAPS)", &self.gpu_upload);
        said_resolved("the fed graphics heap in card memory the CPU maps (LARP_FED_MAPPED)", &self.fed_mapped);
        said_resolved("the sun's shadow cascades share their pipelines (LARP_DYNAMIC_DEPTH_BIAS)", &self.dynamic_depth_bias);
        // The line the fed heap's switch said before it was chosen here.
        tracing::info!(on = self.fed_mapped.on, "perf: the fed graphics heap in card memory the CPU maps (LARP_FED_MAPPED)");
    }
}

fn said_resolved(label: &str, feature: &Resolved) {
    tracing::info!("host feature: {label}: {}; {}", if feature.on { "on" } else { "off" }, feature.why);
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapped_memory_follows_the_host_with_the_switches_unset() {
        use Switch::{Auto, Off, On};
        let rebar = Caps { gpu_upload_heaps: true, ..Caps::default() };
        let f = Features::choose_with(&rebar, Auto, Auto, Auto);
        assert!(f.gpu_upload.on && f.fed_mapped.on && f.fed_mapped_asked);
        // Without the heaps the fed heap still asks, and is told no (as before).
        let f = Features::choose_with(&Caps::default(), Auto, Auto, Auto);
        assert!(!f.gpu_upload.on && !f.fed_mapped.on && f.fed_mapped_asked);
        // The fed heap's own switch turns only it off; the paths' switch turns both.
        let f = Features::choose_with(&rebar, Auto, Off, Auto);
        assert!(f.gpu_upload.on && !f.fed_mapped.on && !f.fed_mapped_asked);
        let f = Features::choose_with(&rebar, Off, On, Auto);
        assert!(!f.gpu_upload.on && !f.fed_mapped.on);
        // The shadows' pipelines by a capability of their own.
        let can = Caps { dynamic_depth_bias: true, ..Caps::default() };
        let bias = |caps: &Caps, switch| Features::choose_with(caps, Auto, Auto, switch).dynamic_depth_bias.on;
        assert!(bias(&can, Auto) && bias(&can, On) && !bias(&can, Off));
        assert!(!bias(&rebar, Auto) && !bias(&rebar, On));
        // Asked for on a host without them: off.
        let f = Features::choose_with(&Caps::default(), On, On, Auto);
        assert!(!f.gpu_upload.on && !f.fed_mapped.on);
    }

}
