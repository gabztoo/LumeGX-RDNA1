//! beta2's [`HostAccess`]: the present side (`lgx-present`) reaches this
//! layer's device, queue and lists through it, by forwarding to what the
//! upscalers call today.

use std::any::Any;

use lgx_present::{HostAccess, ListAccess};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES,
    ID3D12CommandQueue, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};

use crate::host::HostList;
use crate::object::This;

/// Registers this layer with the present side: its host access and, until
/// frame generation moves there, whether frames are being generated (for
/// Anti-Lag 2). The first registration of a run wins.
pub fn register_present() {
    lgx_present::set_host(&Beta2Host);
    lgx_present::antilag::generating_from(frames_generated);
}

/// Whether frames are being generated: larp's own NGX/FSR path took a count
/// at a present, or Intel's swap chain generates.
fn frames_generated() -> bool {
    crate::dlssfg::generated_each() != 0 || crate::xefg::presents()
}

/// This layer, as the present side sees it. The host device is made at the
/// first ask, as `crate::host::host` makes it for every other caller.
#[derive(Debug, Clone, Copy, Default)]
pub struct Beta2Host;

impl HostAccess for Beta2Host {
    fn maker_left_alone(&self) -> Result<(), String> { crate::uploadheaps::maker_left_alone() }

    fn device(&self) -> Option<&ID3D12Device> {
        crate::host::host().map(|host| &host.device)
    }

    fn graphics_queue(&self) -> Option<&ID3D12CommandQueue> {
        crate::host::host().map(crate::host::Host::graphics_queue)
    }

    fn with_list(&self, title_list: usize, f: &mut dyn FnMut(&mut dyn ListAccess)) -> bool {
        let mut ran = false;
        crate::list::with_state(title_list as This, |list, state| {
            ran = true;
            f(&mut AtPoint { list, state });
        });
        ran
    }
}

/// A host list and the title state bound on it (`crate::list::with_state`).
struct AtPoint<'a> {
    list: &'a HostList,
    state: &'a mut crate::draw::State,
}

impl ListAccess for AtPoint<'_> {
    fn list(&self) -> &ID3D12GraphicsCommandList {
        self.list.list()
    }

    /// An upscaler's input and output take the steps they take today
    /// (`crate::dlss::input_resource`, `output_resource`).
    fn resource(&mut self, title_resource: usize, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
        let resource = title_resource as This;
        match state {
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE => crate::dlss::input_resource(self.list, resource),
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS => crate::dlss::output_resource(self.list, resource),
            _ if resource.is_null() => None,
            _ => {
                crate::list::uses(self.list, resource, state.0 as u32);
                crate::resource::host_resource(resource)
            }
        }
        .cloned()
    }

    fn transition(&mut self, title_resource: usize, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) {
        crate::barriers::title_transition(self.list, title_resource, u32::MAX, from.0 as u32, to.0 as u32);
    }

    fn after_foreign(&mut self) {
        self.state.after_foreign(self.list);
    }

    fn hold(&mut self, keep: Box<dyn Any + Send>) {
        self.list.hold(keep);
    }

    fn upscaler_input(&mut self, colour: usize, reset: bool) {
        crate::screenprobes::lit(self.list, self.state, colour as This, reset);
    }

    fn zone(&mut self, name: &'static str) {
        crate::cardzones::own(self.list, name);
    }
}
