//! Raw FFI for what ash 0.38 (Vulkan 1.3.281) lacks: VK_KHR_pipeline_binary and the PipelineCreateFlags2 bits it uses,
//! and VK_EXT_descriptor_heap.

use ash::vk;
use std::ffi::c_void;

pub const ST_PIPELINE_BINARY_FEATURES: i32 = 1000483000;
pub const ST_PIPELINE_BINARY_CREATE_INFO: i32 = 1000483001;
pub const ST_PIPELINE_BINARY_INFO: i32 = 1000483002;
pub const ST_PIPELINE_BINARY_KEY: i32 = 1000483003;
pub const ST_PIPELINE_BINARY_DATA_INFO: i32 = 1000483006;
pub const ST_PIPELINE_BINARY_HANDLES_INFO: i32 = 1000483009;
pub const ST_PIPELINE_CREATE_FLAGS_2: i32 = 1000470005;

/// VK_PIPELINE_CREATE_2_CAPTURE_DATA_BIT_KHR.
pub const CREATE_2_CAPTURE_DATA: u64 = 0x8000_0000;

#[repr(C)]
pub struct PbFeatures {
    pub s_type: i32,
    pub p_next: *mut c_void,
    pub pipeline_binaries: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PbKey {
    pub s_type: i32,
    pub p_next: *mut c_void,
    pub key_size: u32,
    pub key: [u8; 32],
}

impl Default for PbKey {
    fn default() -> Self {
        PbKey { s_type: ST_PIPELINE_BINARY_KEY, p_next: std::ptr::null_mut(), key_size: 0, key: [0; 32] }
    }
}

#[repr(C)]
pub struct PbData {
    pub size: usize,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct PbKeysAndData {
    pub count: u32,
    pub keys: *const PbKey,
    pub data: *const PbData,
}

#[repr(C)]
pub struct PbCreate {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub keys_and_data: *const PbKeysAndData,
    pub pipeline: vk::Pipeline,
    pub pipeline_ci: *const c_void,
}

#[repr(C)]
pub struct PbHandles {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub count: u32,
    pub binaries: *mut u64,
}

#[repr(C)]
pub struct PbDataInfo {
    pub s_type: i32,
    pub p_next: *mut c_void,
    pub binary: u64,
}

#[repr(C)]
pub struct PbInfo {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub count: u32,
    pub binaries: *const u64,
}

#[repr(C)]
pub struct Flags2 {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub flags: u64,
}

pub const ST_BIND_HEAP: i32 = 1000135003;
pub const ST_PUSH_DATA: i32 = 1000135004;
pub const ST_DESCRIPTOR_HEAP_FEATURES: i32 = 1000135009;
pub const ST_UNTYPED_POINTERS_FEATURES: i32 = 1000387000;
/// VK_PIPELINE_CREATE_2_DESCRIPTOR_HEAP_BIT_EXT: no layout; descriptors from the bound heaps, push data for constants.
pub const CREATE_2_DESCRIPTOR_HEAP: u64 = 0x10_0000_0000;
/// VK_BUFFER_USAGE_DESCRIPTOR_HEAP_BIT_EXT.
pub const USAGE_DESCRIPTOR_HEAP: u32 = 0x1000_0000;

#[repr(C)]
pub struct HeapFeatures {
    pub s_type: i32,
    pub p_next: *mut c_void,
    pub descriptor_heap: u32,
    pub capture_replay: u32,
}

/// VkPhysicalDeviceMaintenance8FeaturesKHR: image copies between a depth or stencil plane and a colour image.
pub const ST_MAINTENANCE_8_FEATURES: i32 = 1000574000;

#[repr(C)]
pub struct Maintenance8Features {
    pub s_type: i32,
    pub p_next: *mut c_void,
    pub maintenance8: u32,
}

#[repr(C)]
pub struct UntypedPointersFeatures {
    pub s_type: i32,
    pub p_next: *mut c_void,
    pub untyped_pointers: u32,
}

#[repr(C)]
pub struct BindHeap {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub address: u64,
    pub size: u64,
    pub reserved_offset: u64,
    pub reserved_size: u64,
}

#[repr(C)]
pub struct PushData {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub offset: u32,
    pub data: *const c_void,
    pub size: usize,
}

pub type CmdBindHeap = unsafe extern "system" fn(vk::CommandBuffer, *const BindHeap);
pub type CmdPushData = unsafe extern "system" fn(vk::CommandBuffer, *const PushData);

/// The VK_EXT_descriptor_heap entry points: the memory shaders take their descriptors from, by address.
#[derive(Clone, Copy)]
pub struct HeapFns {
    pub bind_resources: CmdBindHeap,
    pub bind_samplers: CmdBindHeap,
    pub push: CmdPushData,
}

impl HeapFns {
    /// # Safety
    /// `device` must be a live device created with VK_EXT_descriptor_heap enabled.
    pub unsafe fn load(instance: &ash::Instance, device: vk::Device) -> Option<Self> {
        unsafe {
            let load = |n: &std::ffi::CStr| instance.get_device_proc_addr(device, n.as_ptr());
            Some(HeapFns {
                bind_resources: std::mem::transmute::<unsafe extern "system" fn(), CmdBindHeap>(load(c"vkCmdBindResourceHeapEXT")?),
                bind_samplers: std::mem::transmute::<unsafe extern "system" fn(), CmdBindHeap>(load(c"vkCmdBindSamplerHeapEXT")?),
                push: std::mem::transmute::<unsafe extern "system" fn(), CmdPushData>(load(c"vkCmdPushDataEXT")?),
            })
        }
    }
}

pub type CreateBinaries = unsafe extern "system" fn(vk::Device, *const PbCreate, *const c_void, *mut PbHandles) -> vk::Result;
pub type GetBinaryData = unsafe extern "system" fn(vk::Device, *const PbDataInfo, *mut PbKey, *mut usize, *mut c_void) -> vk::Result;
pub type DestroyBinary = unsafe extern "system" fn(vk::Device, u64, *const c_void);

/// `VkReleaseCapturedPipelineDataInfoKHR`.
#[repr(C)]
pub struct ReleaseInfo {
    pub s_type: i32,
    pub p_next: *mut c_void,
    pub pipeline: vk::Pipeline,
}
pub const ST_RELEASE_CAPTURED_PIPELINE_DATA_INFO: i32 = 1000483005;
pub type ReleaseCaptured = unsafe extern "system" fn(vk::Device, *const ReleaseInfo, *const c_void) -> vk::Result;

/// The VK_KHR_pipeline_binary entry points.
#[derive(Clone, Copy)]
pub struct PipelineBinaryFns {
    pub create: CreateBinaries,
    pub get_data: GetBinaryData,
    pub destroy: DestroyBinary,
    /// Lets go of what a pipeline kept for its capture.
    pub release: ReleaseCaptured,
}

impl PipelineBinaryFns {
    /// # Safety
    /// `device` must be a live device created with VK_KHR_pipeline_binary enabled.
    pub unsafe fn load(instance: &ash::Instance, device: vk::Device) -> Option<Self> {
        unsafe {
            let load = |n: &std::ffi::CStr| instance.get_device_proc_addr(device, n.as_ptr());
            Some(PipelineBinaryFns {
                create: std::mem::transmute::<unsafe extern "system" fn(), CreateBinaries>(load(c"vkCreatePipelineBinariesKHR")?),
                get_data: std::mem::transmute::<unsafe extern "system" fn(), GetBinaryData>(load(c"vkGetPipelineBinaryDataKHR")?),
                destroy: std::mem::transmute::<unsafe extern "system" fn(), DestroyBinary>(load(c"vkDestroyPipelineBinaryKHR")?),
                release: std::mem::transmute::<unsafe extern "system" fn(), ReleaseCaptured>(load(c"vkReleaseCapturedPipelineDataKHR")?),
            })
        }
    }
}
