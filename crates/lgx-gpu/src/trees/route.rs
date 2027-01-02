//! One choice before the first view, translation or build. Published views cannot change representation.
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Path {
    Off,
    /// The light without rays ([`crate::pso::simple`]).
    Simple,
    Fallback,
    Native(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Request {
    Off,
    Simple,
    Auto,
    Native,
    Fallback,
}

/// Capture explicit preferences before the other backend fills in its own adapter defaults.
pub fn light_preference(file: Option<bool>) {
    request_for(file);
}

fn request() -> Request {
    request_for(None)
}

fn request_for(file: Option<bool>) -> Request {
    static REQUEST: OnceLock<Request> = OnceLock::new();
    *REQUEST.get_or_init(|| match std::env::var("LGX_LIGHT_PATH").as_deref() {
        Ok("auto") => {
            let simple = std::env::var("LARP_SCREEN_PROBES_LIGHT").ok().filter(|v| !v.trim().is_empty())
                .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "simple" | "1"))
                .or(file).unwrap_or(false);
            if simple || larp_core::switch::on("LARP_SIMPLE_FLAT") {
                Request::Simple
            } else if larp_core::switch::on("LARP_RT_LOWERED") || std::env::var("LARP_RAY_QUERIES").as_deref() == Ok("0") {
                Request::Fallback
            } else {
                Request::Auto
            }
        }
        Ok("native") => Request::Native,
        Ok("fallback") => Request::Fallback,
        Ok("simple") => Request::Simple,
        Ok("off") => Request::Off,
        Err(std::env::VarError::NotPresent) if larp_core::switch::on(super::SWITCH) => Request::Native,
        Err(std::env::VarError::NotPresent) => Request::Off,
        _ => {
            tracing::warn!("lgx lighting: unknown LGX_LIGHT_PATH, disabling rays");
            Request::Off
        }
    })
}

pub(crate) fn request_native() -> bool {
    matches!(request(), Request::Auto | Request::Native) && crate::pso::spirv::on() && crate::pso::admit::light_paths().0
}

/// A card with less memory than this draws no rays.
const LEAST_LOCAL: u64 = 7 << 30;

#[derive(Debug, Clone, Copy)]
struct Support {
    spirv: bool,
    query: bool,
    positions: bool,
    local: u64,
    free: u64,
    native: bool,
    fallback: bool,
    simple: bool,
}

impl Support {
    fn choose(self, want: Request, prepare: impl FnOnce() -> Option<u64>) -> Path {
        // (Where rays were asked for and have no room, a light without them is better than none.)
        let without = if self.simple && want != Request::Off { Path::Simple } else { Path::Off };
        if matches!(want, Request::Off | Request::Simple) || !self.spirv || self.local < LEAST_LOCAL || self.free < 512 << 20 {
            return without;
        }
        if want != Request::Fallback && self.native && self.query && self.positions
            && self.free >= super::pool::MOST + super::record::WORK
            && let Some(base) = prepare()
        {
            return Path::Native(base);
        }
        if self.fallback { Path::Fallback } else { without }
    }
}

/// Whether the light without rays is drawn because it was asked for, and not for want of room.
pub(super) fn simple_asked() -> bool {
    request() == Request::Simple
}

/// Whether [`chosen`] will have no rays, known from what was asked for and the card's `heaps` alone.
pub(super) fn without_rays(heaps: &[ash::vk::MemoryHeap]) -> bool {
    settled(request(), heaps)
}

fn settled(want: Request, heaps: &[ash::vk::MemoryHeap]) -> bool {
    let local = heaps.iter().filter(|h| h.flags.contains(ash::vk::MemoryHeapFlags::DEVICE_LOCAL)).map(|h| h.size).max();
    want == Request::Simple || want != Request::Off && local.is_some_and(|l| l < LEAST_LOCAL)
}

pub(super) fn chosen() -> Path {
    static PATH: OnceLock<Path> = OnceLock::new();
    *PATH.get_or_init(|| {
        let want = request();
        if want == Request::Off {
            return Path::Off;
        }
        let Some(host) = crate::host::vk() else { return Path::Off };
        let dev = &host.dev;
        let (local, free) = dev.heap_budgets().into_iter().enumerate()
            .filter(|(_, (_, _, local))| *local)
            .map(|(i, (used, budget, _))| {
                let size = dev.mem_props.memory_heaps[i].size;
                let limit = if budget == 0 { size } else { budget.min(size) };
                (size, limit.saturating_sub(used))
            })
            .max().unwrap_or_default();
        let (native, fallback) = crate::pso::admit::light_paths();
        let support = Support {
            spirv: crate::pso::spirv::on(), query: dev.caps.ray_query, positions: dev.caps.position_fetch,
            local, free, native, fallback, simple: crate::pso::simple::possible(host),
        };
        let path = support.choose(want, || {
            super::record::builder()?;
            super::names::base()
        });
        tracing::info!(?want, ?support, ?path, "lgx lighting: selected for this device");
        path
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_choice_is_stable_before_recording() {
        if request() == Request::Off {
            assert_eq!(chosen(), Path::Off);
            return;
        }
        let Some(host) = crate::host::vk() else {
            eprintln!("skipped: no Vulkan card");
            return;
        };
        let path = chosen();
        eprintln!("{} lighting {path:?}, query {}, fetch {}", host.caps.adapter_name, host.dev.caps.ray_query, host.dev.caps.position_fetch);
        assert_eq!(chosen(), path);
        let (native, fallback) = crate::pso::admit::light_paths();
        match path {
            Path::Native(base) => {
                assert!(native && host.dev.caps.ray_query && host.dev.caps.position_fetch);
                assert!(super::super::valid(base));
                assert!(crate::mem::title().card_holds(base, 256));
                assert_eq!(super::super::cell_base(), Some(base));
            }
            Path::Fallback => assert!(fallback && !super::super::on()),
            Path::Simple => assert!(!super::super::on() && crate::pso::simple::possible(host)),
            Path::Off => assert!(!super::super::on()),
        }
    }

    /// What is settled from the card's size is what is chosen for it later.
    #[test]
    fn a_small_card_is_known_to_have_no_rays() {
        let heaps = |gib: u64| [
            ash::vk::MemoryHeap { size: 32 << 30, flags: ash::vk::MemoryHeapFlags::empty() },
            ash::vk::MemoryHeap { size: gib << 30, flags: ash::vk::MemoryHeapFlags::DEVICE_LOCAL },
        ];
        for want in [Request::Auto, Request::Native, Request::Fallback] {
            assert!(settled(want, &heaps(6)) && !settled(want, &heaps(8)) && !settled(want, &[]), "{want:?}");
            let small = Support { spirv: true, query: true, positions: true, local: 6 << 30, free: 5 << 30, native: true, fallback: true, simple: true };
            assert_eq!(small.choose(want, || Some(256)), Path::Simple);
        }
        assert!(settled(Request::Simple, &heaps(8)) && !settled(Request::Off, &heaps(6)));
    }

    #[test]
    fn paths_require_matching_programs_memory_and_features() {
        let all = Support { spirv: true, query: true, positions: true, local: 8 << 30, free: 2 << 30, native: true, fallback: true, simple: false };
        let unused = || panic!("unexpected native allocation");
        assert_eq!(all.choose(Request::Auto, || Some(256)), Path::Native(256));
        assert_eq!(all.choose(Request::Native, || None), Path::Fallback);
        assert_eq!(all.choose(Request::Fallback, unused), Path::Fallback);
        assert_eq!(all.choose(Request::Off, unused), Path::Off);
        for s in [Support { query: false, ..all }, Support { positions: false, ..all },
                  Support { native: false, ..all }, Support { free: 1 << 30, ..all }] {
            assert_eq!(s.choose(Request::Auto, unused), Path::Fallback);
            assert_eq!(Support { fallback: false, ..s }.choose(Request::Native, unused), Path::Off);
        }
        for s in [Support { local: 6 << 30, ..all }, Support { free: 0, ..all }, Support { spirv: false, ..all }] {
            assert_eq!(s.choose(Request::Auto, unused), Path::Off);
            assert_eq!(Support { simple: true, ..s }.choose(Request::Auto, unused), Path::Simple, "no room for rays");
        }
        let simple = Support { simple: true, ..all };
        assert_eq!(simple.choose(Request::Simple, unused), Path::Simple);
        assert_eq!(all.choose(Request::Simple, unused), Path::Off);
        assert_eq!(simple.choose(Request::Off, unused), Path::Off);
        assert_eq!(simple.choose(Request::Auto, || Some(256)), Path::Native(256));
        assert_eq!(Support { native: false, ..simple }.choose(Request::Auto, unused), Path::Fallback);
    }
}
