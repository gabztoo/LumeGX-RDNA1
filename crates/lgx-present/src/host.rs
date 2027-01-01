//! What the present side needs of the render layer: the host device
//! and queue, and the host list at the point of a title list where an
//! upscaler's dispatch stands.
//!
//! The layer registers its implementation once ([`set_host`]); the present
//! code finds it with [`host`].

use std::any::Any;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATES, ID3D12CommandQueue, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};

/// The render layer, as the present side sees it.
pub trait HostAccess: Sync {
    fn maker_left_alone(&self) -> Result<(), String> { Ok(()) }
    /// The host device; none before the layer made it.
    fn device(&self) -> Option<&ID3D12Device>;
    /// The host queue the title's graphics work and the presents go to.
    fn graphics_queue(&self) -> Option<&ID3D12CommandQueue>;
    /// Runs `f` on the host list at the current point of the title's list
    /// `title_list`; false (and `f` not run) when there is none.
    fn with_list(&self, title_list: usize, f: &mut dyn FnMut(&mut dyn ListAccess)) -> bool;
}

/// A host list at a point of a title list, inside [`HostAccess::with_list`].
pub trait ListAccess {
    /// The host list; what is recorded into it runs at that point.
    fn list(&self) -> &ID3D12GraphicsCommandList;
    /// The host resource of the title's resource `title_resource`, in
    /// `state` on this list and kept alive until the list ran; none when it
    /// has no host resource.
    fn resource(&mut self, title_resource: usize, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource>;
    /// Moves the title's resource from the state the title declared to the
    /// one a foreign pass needs, or back (the caller makes both calls).
    fn transition(&mut self, title_resource: usize, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES);
    /// Foreign commands (a runtime's) were recorded: the title's bound state
    /// is set again before its next draw or dispatch.
    fn after_foreign(&mut self);
    /// Keeps `keep` alive until the list ran.
    fn hold(&mut self, keep: Box<dyn Any + Send>);
    /// The upscaler's colour input `colour` (a title resource), for the
    /// layer's lighting set; `reset`: the title asked for a history reset.
    fn upscaler_input(&mut self, colour: usize, reset: bool);
    /// Names the card time that follows on this list (diagnostics).
    fn zone(&mut self, name: &'static str);
}

static HOST: OnceLock<&'static dyn HostAccess> = OnceLock::new();

/// Registers the render layer's [`HostAccess`]; the first call wins, a later
/// one returns false.
pub fn set_host(host: &'static dyn HostAccess) -> bool {
    HOST.set(host).is_ok()
}

/// The render layer's [`HostAccess`], once registered.
pub fn host() -> Option<&'static dyn HostAccess> {
    HOST.get().copied()
}

/// The host device, where a layer registered and made one.
pub fn device() -> Option<&'static ID3D12Device> {
    host()?.device()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoHost;

    impl HostAccess for NoHost {
        fn device(&self) -> Option<&ID3D12Device> {
            None
        }
        fn graphics_queue(&self) -> Option<&ID3D12CommandQueue> {
            None
        }
        fn with_list(&self, _title_list: usize, _f: &mut dyn FnMut(&mut dyn ListAccess)) -> bool {
            false
        }
    }

    #[test]
    fn first_registration_wins() {
        static FIRST: NoHost = NoHost;
        static SECOND: NoHost = NoHost;
        assert!(set_host(&FIRST));
        assert!(!set_host(&SECOND));
        let host = host().expect("registered");
        assert!(std::ptr::addr_eq(host, &FIRST as &dyn HostAccess));
        assert!(device().is_none());
        assert!(!host.with_list(0x1000, &mut |_| unreachable!()));
    }
}
