//! Buffer shader resource views by byte offset.
//!
//! `ID3D12Device::CreateShaderResourceView` places a buffer view by element
//! and, on Microsoft's runtime, takes none that ends past the buffer's
//! first 4 GiB: it removes the device (DXGI_ERROR_INVALID_CALL), with or
//! without the debug layer, for raw, typed and structured views alike
//! (measured on D3D12Core 10.0.26100.9278 and on the Agility SDK's
//! 1.620.2; a raw view ending at byte
//! 0xFFFFFFC0 is taken, one ending at 0xFFFFFFF0 is not; unordered access
//! views are not held to it; vkd3d-proton takes any). A view inside a
//! host copy longer than 4 GiB needs a byte offset; the buffers of pieces
//! (`crate::pieces`) are far shorter.
//!
//! `ID3D12Device15::TryCreateShaderResourceView` with
//! `D3D12_SRV_DIMENSION_BUFFER_BYTE_OFFSET` places the view by a 64-bit
//! byte offset and size (Microsoft's `D3D12RevisedCreateViews.md`), is
//! taken anywhere in the buffer, and answers a view it refuses with an
//! error in place of the removal. It needs the Agility SDK's runtime
//! (`apps/larp` names it to the loader) and a driver that reports
//! `D3D12_OPTIONS22.CreateByteOffsetViewsSupported`. Where the device has
//! it every buffer view is made that way; where it has not (vkd3d-proton),
//! by element as before.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// `ID3D12Device15`.
const DEVICE15: GUID = GUID::from_u128(0x76cff76f_1e9b_4450_8cdc_34f1af788e5b);
/// `D3D12_FEATURE_D3D12_OPTIONS22`.
const OPTIONS22: D3D12_FEATURE = D3D12_FEATURE(65);
/// `D3D12_SRV_DIMENSION_BUFFER_BYTE_OFFSET`.
const BYTE_OFFSET: D3D12_SRV_DIMENSION = D3D12_SRV_DIMENSION(12);
/// The last byte a view by element may end at on Microsoft's runtime (measured: a raw view
/// ending at 0xFFFFFFC0 is taken, one ending at 0xFFFFFFF0 is not; see the module notes).
const LIMIT: u64 = 0xFFFF_FFC0;

/// `D3D12_SHADER_RESOURCE_VIEW_DESC` with its `D3D12_BUFFER_SRV_BYTE_OFFSET`.
#[repr(C)]
struct Desc {
    format: DXGI_FORMAT,
    dimension: D3D12_SRV_DIMENSION,
    mapping: u32,
    offset: u64,
    size: u64,
    stride: u32,
    flags: D3D12_BUFFER_SRV_FLAGS,
}
const _: () = assert!(size_of::<Desc>() == size_of::<D3D12_SHADER_RESOURCE_VIEW_DESC>());

type TryCreate =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *const Desc, D3D12_CPU_DESCRIPTOR_HANDLE) -> HRESULT;

/// The device as `ID3D12Device15`, with its `TryCreateShaderResourceView`.
struct ByOffset {
    device: IUnknown,
    create: TryCreate,
}
// SAFETY: a D3D12 device is free-threaded.
unsafe impl Send for ByOffset {}
// SAFETY: as above.
unsafe impl Sync for ByOffset {}

/// Asked of the host device once, and said.
fn by_offset(device: &ID3D12Device) -> Option<&'static ByOffset> {
    static BY_OFFSET: OnceLock<Option<ByOffset>> = OnceLock::new();
    BY_OFFSET
        .get_or_init(|| {
            // `D3D12_FEATURE_DATA_D3D12_OPTIONS22`: BOOL ShaderExecutionReorderingActuallyReorders,
            // BOOL CreateByteOffsetViewsSupported, UINT Max1DDispatchSize, UINT Max1DDispatchMeshSize.
            let mut options = [0i32; 4];
            // SAFETY: writes `options` of the given size.
            let asked =
                unsafe { device.CheckFeatureSupport(OPTIONS22, options.as_mut_ptr().cast(), size_of_val(&options) as u32) };
            let supported = asked.is_ok() && options[1] != 0;
            let mut raw: *mut c_void = std::ptr::null_mut();
            // SAFETY: a live device; `raw` takes a reference of its own.
            let device15 = unsafe { device.query(&DEVICE15, &mut raw) }
                .ok()
                .ok()
                .filter(|()| !raw.is_null())
                // SAFETY: the reference `query` gave.
                .map(|()| unsafe { IUnknown::from_raw(raw) });
            tracing::info!(
                device15 = device15.is_some(),
                asked = ?asked.as_ref().err(),
                supported,
                "buffer views by byte offset (ID3D12Device15, D3D12_OPTIONS22): without them a view ending past a \
                 buffer's first 4 GiB is refused by Microsoft's runtime, which removes the device"
            );
            let device = device15.filter(|_| supported)?;
            // `ID3D12Device15` adds RegisterTrimNotificationCallback,
            // UnregisterTrimNotificationCallback and then
            // TryCreateShaderResourceView to `ID3D12Device14`'s methods.
            let index = size_of::<ID3D12Device14_Vtbl>() / size_of::<usize>() + 2;
            // SAFETY: a COM object's first word is its table of methods,
            // which for this interface has more than `index` entries.
            let create = unsafe { *(*device.as_raw().cast::<*const TryCreate>()).add(index) };
            Some(ByOffset { device, create })
        })
        .as_ref()
}

/// Whether a typed view of elements of `element` bytes may begin `lead` bytes off its elements' grid
/// in a buffer ([`off_element`]): the format allows it ([`allowed`]), the device has views by byte
/// offset and refused none of those yet, and `LARP_TYPED_BY_BYTE` is `1`.
pub(crate) fn any_byte(device: &ID3D12Device, element: u64, lead: u64) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    allowed(element, lead)
        && *ON.get_or_init(|| {
            let on = std::env::var("LARP_TYPED_BY_BYTE").is_ok_and(|v| v.trim() == "1");
            if on {
                tracing::info!(
                    card_has_them = by_offset(device).is_some(),
                    "LARP_TYPED_BY_BYTE: views of 12-byte elements off their grid are made by byte offset where the card has such views"
                );
            }
            on
        })
        && !REFUSED.load(std::sync::atomic::Ordering::Relaxed)
        && by_offset(device).is_some()
}

/// Microsoft's `D3D12RevisedCreateViews.md`, "Runtime validation": "Formats with a size that is a power
/// of 2 should have `Offset` aligned to format size", others "aligned to the channel size of the format
/// (e.g., R32G32B32_FLOAT is 12 bytes, but requires a 4-byte alignment)". Of the title's formats those
/// of 12 bytes alone are no power of two.
fn allowed(element: u64, lead: u64) -> bool {
    element == 12 && lead.is_multiple_of(4)
}

static REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// As [`srv`], of a typed view whose elements begin `lead` bytes into `buffer`, off its elements'
/// grid. False if refused: the slot is as it was, and [`any_byte`] is false from then on.
pub(crate) fn off_element(
    device: &ID3D12Device,
    buffer: &ID3D12Resource,
    desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
    element: u64,
    lead: u64,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
) -> bool {
    let Some(by_offset) = by_offset(device) else { return false };
    let made = by_offset.make(buffer, desc, element, lead, at);
    if made.is_err() {
        REFUSED.store(true, std::sync::atomic::Ordering::Relaxed);
        tracing::warn!(
            error = %windows::core::Error::from(made),
            format = desc.Format.0,
            element,
            lead,
            "typed buffer view off its element's grid by byte offset: refused; such views use a buffer on the grid from here on"
        );
        return false;
    }
    crate::shows::wrote(at, Some(buffer), "as a buffer view");
    true
}

impl ByOffset {
    fn make(
        &self,
        buffer: &ID3D12Resource,
        desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
        element: u64,
        lead: u64,
        at: D3D12_CPU_DESCRIPTOR_HANDLE,
    ) -> HRESULT {
        let by_bytes = by_bytes(desc, element, lead);
        // SAFETY: the device's own method, a live buffer, a slot of a heap of ours.
        unsafe { (self.create)(self.device.as_raw(), buffer.as_raw(), &by_bytes, at) }
    }
}

/// `desc`, a view of elements of `element` bytes that begin `lead` bytes into the buffer, by bytes.
fn by_bytes(desc: &D3D12_SHADER_RESOURCE_VIEW_DESC, element: u64, lead: u64) -> Desc {
    // SAFETY: the caller's view is a buffer's.
    let view = unsafe { desc.Anonymous.Buffer };
    Desc {
        format: desc.Format,
        dimension: BYTE_OFFSET,
        mapping: desc.Shader4ComponentMapping,
        offset: lead + view.FirstElement * element,
        size: u64::from(view.NumElements) * element,
        stride: view.StructureByteStride,
        flags: view.Flags,
    }
}

/// The buffer view `desc` (dimension BUFFER) of `buffer` into the slot `at`:
/// by byte offset where the device has it, else by element. `element` is the
/// bytes of one of its elements (4 for a raw view, the stride of a
/// structured one, the format's size of a typed one). A view the runtime
/// refuses by byte offset is made a null one, said once: left as it was, the
/// slot went on showing a buffer that may be gone by the time a shader reads
/// it. Whether the slot shows the buffer now.
pub(crate) fn srv(
    device: &ID3D12Device,
    buffer: &ID3D12Resource,
    desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
    element: u64,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
) -> bool {
    let Some(by_offset) = by_offset(device).filter(|_| element > 0) else {
        // By element (a device without byte offset views, AMD RDNA 2 among them): a view that
        // ends past the buffer's first 4 GiB is one Microsoft's runtime does not take (see the
        // module notes); on such a device it removed the device or left a view that faulted.
        // It is made a null view instead, said once.
        // SAFETY: the caller's view is a buffer's.
        let view = unsafe { desc.Anonymous.Buffer };
        let end = (view.FirstElement + u64::from(view.NumElements)).saturating_mul(element);
        if element > 0 && end > LIMIT {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    end = format_args!("{end:#x}"),
                    first = view.FirstElement,
                    count = view.NumElements,
                    element,
                    "buffer view by element ending past 4 GiB (no byte offset views on this device): made null (said once)"
                );
            });
            // SAFETY: a null view of the same kind into a slot of a heap of ours.
            unsafe { device.CreateShaderResourceView(None, Some(desc), at) };
            crate::shows::wrote(at, None, "as a null buffer view");
            return false;
        }
        // SAFETY: a live buffer and a slot of a heap of ours.
        unsafe { device.CreateShaderResourceView(buffer, Some(desc), at) };
        crate::shows::wrote(at, Some(buffer), "as a buffer view");
        return true;
    };
    let made = by_offset.make(buffer, desc, element, 0, at);
    if made.is_ok() {
        crate::shows::wrote(at, Some(buffer), "as a buffer view");
        true
    } else {
        // SAFETY: a null view of the same kind into a slot of a heap of ours.
        unsafe { device.CreateShaderResourceView(None, Some(desc), at) };
        crate::shows::wrote(at, None, "as a null buffer view");
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            let by_bytes = by_bytes(desc, element, 0);
            tracing::warn!(
                error = %windows::core::Error::from(made),
                format = desc.Format.0,
                offset = format_args!("{:#x}", by_bytes.offset),
                size = format_args!("{:#x}", by_bytes.size),
                stride = by_bytes.stride,
                flags = by_bytes.flags.0,
                "buffer view by byte offset: refused, made null (said once)"
            );
        });
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT;

    #[test]
    fn a_view_off_its_elements_grid_begins_at_its_byte() {
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32G32B32_FLOAT,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV { FirstElement: 5, NumElements: 7, ..Default::default() },
            },
        };
        let of = |lead| {
            let d = by_bytes(&desc, 12, lead);
            (d.offset, d.size, d.stride)
        };
        assert_eq!((of(0), of(8)), ((60, 84, 0), (68, 84, 0)));
        assert!(allowed(12, 4) && allowed(12, 8) && !allowed(12, 6) && !allowed(16, 4) && !allowed(8, 4));
    }

    /// 12-byte views at every lead, by byte offset in the buffer itself, read by a compute program and by
    /// a vertex program: every word is the one that lies there, over the 64 KiB lines and to the last
    /// whole element of the buffer, and one element past the view is zero.
    #[test]
    #[ignore = "a test of the card and its driver: a moment"]
    fn views_off_their_elements_grid_read_the_right_words() {
        use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_POINTLIST, Fxc::D3DCompile, ID3DBlob};
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32G32B32_UINT, DXGI_SAMPLE_DESC};
        use windows::core::{PCSTR, s};
        const SOURCE: &str = "
            Buffer<T> v : register(t0);
            RWByteAddressBuffer o : register(u0);
            cbuffer k : register(b0) { uint count; uint at; }
            void one(uint i) { if (i <= count) o.Store3(at + i * 12, asuint(v[i])); }
            [numthreads(64, 1, 1)] void cs(uint i : SV_DispatchThreadID) { one(i); }
            float4 vs(uint i : SV_VertexID) : SV_Position { one(i); return float4(9, 9, 9, 1); }";
        const BYTES: u64 = 192 << 10;
        const ROOM: u64 = BYTES + 256;
        // (Every one a float that no conversion changes.)
        let word = |i: u64| 0x3f00_0000 + i as u32;
        let d = &crate::host::host().expect("a host device").device;
        assert!(any_byte(d, 12, 4), "this card has no views by byte offset: it goes the old way");
        // SAFETY: plain creations; everything lives until the fence is reached.
        unsafe {
            let buffer = |kind, bytes, flags, state| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: bytes,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: flags,
                    ..Default::default()
                };
                let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                let mut made: Option<ID3D12Resource> = None;
                d.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("a buffer");
                made.expect("a buffer")
            };
            let mapped = |b: &ID3D12Resource| {
                let mut at = std::ptr::null_mut();
                b.Map(0, None, Some(&mut at)).expect("mapped");
                at.cast::<u32>()
            };
            // Format, lead, first element, elements; each by the compute and by the vertex program.
            let mut cases = Vec::new();
            for float in [false, true] {
                for lead in [0u64, 4, 8] {
                    let all = (BYTES - lead) / 12;
                    for (first, count) in [(0, all), (5_400, 200), (all - 1, 1)] {
                        cases.extend([(float, lead, first, count, false), (float, lead, first, count, true)]);
                    }
                }
            }
            let (none, writes) = (D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
            let size = cases.len() as u64 * ROOM;
            let up = buffer(D3D12_HEAP_TYPE_UPLOAD, BYTES, none, D3D12_RESOURCE_STATE_GENERIC_READ);
            let own = buffer(D3D12_HEAP_TYPE_DEFAULT, BYTES, writes, D3D12_RESOURCE_STATE_COMMON);
            let out = buffer(D3D12_HEAP_TYPE_DEFAULT, size, writes, D3D12_RESOURCE_STATE_COMMON);
            let back = buffer(D3D12_HEAP_TYPE_READBACK, size, none, D3D12_RESOURCE_STATE_COPY_DEST);
            (0..BYTES / 4).for_each(|i| mapped(&up).add(i as usize).write(word(i)));
            let views: ID3D12DescriptorHeap = d
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: cases.len() as u32,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    ..Default::default()
                })
                .expect("a view heap");
            let step = d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let range =
                D3D12_DESCRIPTOR_RANGE { RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV, NumDescriptors: 1, ..Default::default() };
            let params = [
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                },
                D3D12_ROOT_PARAMETER { ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV, ..Default::default() },
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 2 },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                },
            ];
            let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 3, pParameters: params.as_ptr(), ..Default::default() };
            let mut blob = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).expect("a root signature");
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize());
            let root: ID3D12RootSignature = d.CreateRootSignature(0, bytes(&blob.expect("one"))).expect("a root signature");
            let program = |float: bool, vertex: bool| {
                let source = SOURCE.replace("<T>", if float { "<float3>" } else { "<uint3>" });
                let (entry, target): (PCSTR, PCSTR) = if vertex { (s!("vs"), s!("vs_5_1")) } else { (s!("cs"), s!("cs_5_1")) };
                let mut code = None;
                D3DCompile(source.as_ptr().cast(), source.len(), None, None, None, entry, target, 0, 0, &mut code, None)
                    .expect("the program");
                let code = code.expect("the program");
                let at = D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() };
                let signature = std::mem::ManuallyDrop::new(Some(root.clone()));
                if vertex {
                    let mut p = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                        pRootSignature: signature,
                        VS: at,
                        SampleMask: u32::MAX,
                        RasterizerState: D3D12_RASTERIZER_DESC {
                            FillMode: D3D12_FILL_MODE_SOLID,
                            CullMode: D3D12_CULL_MODE_NONE,
                            ..Default::default()
                        },
                        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        ..Default::default()
                    };
                    let made: ID3D12PipelineState = d.CreateGraphicsPipelineState(&p).expect("a pipeline");
                    std::mem::ManuallyDrop::drop(&mut p.pRootSignature);
                    made
                } else {
                    let mut p = D3D12_COMPUTE_PIPELINE_STATE_DESC { pRootSignature: signature, CS: at, ..Default::default() };
                    let made: ID3D12PipelineState = d.CreateComputePipelineState(&p).expect("a pipeline");
                    std::mem::ManuallyDrop::drop(&mut p.pRootSignature);
                    made
                }
            };
            let programs = [[program(false, false), program(false, true)], [program(true, false), program(true, true)]];
            let queue: ID3D12CommandQueue = d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            let alloc: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let l: ID3D12GraphicsCommandList = d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
            l.CopyBufferRegion(&own, 0, &up, 0, BYTES);
            let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            l.ResourceBarrier(&[crate::host::transition(&own, D3D12_RESOURCE_STATE_COPY_DEST, read)]);
            l.SetDescriptorHeaps(&[Some(views.clone())]);
            l.SetComputeRootSignature(&root);
            l.SetGraphicsRootSignature(&root);
            l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_POINTLIST);
            for (n, &(float, lead, first, count, vertex)) in cases.iter().enumerate() {
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: if float { DXGI_FORMAT_R32G32B32_FLOAT } else { DXGI_FORMAT_R32G32B32_UINT },
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { FirstElement: first, NumElements: count as u32, ..Default::default() },
                    },
                };
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: views.GetCPUDescriptorHandleForHeapStart().ptr + n * step };
                assert!(off_element(d, &own, &desc, 12, lead, at), "refused: {:?}", cases[n]);
                let table = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: views.GetGPUDescriptorHandleForHeapStart().ptr + (n * step) as u64 };
                let k = [count as u32, (n as u64 * ROOM) as u32];
                l.SetPipelineState(&programs[usize::from(float)][usize::from(vertex)]);
                if vertex {
                    l.SetGraphicsRootDescriptorTable(0, table);
                    l.SetGraphicsRootUnorderedAccessView(1, out.GetGPUVirtualAddress());
                    l.SetGraphicsRoot32BitConstants(2, 2, k.as_ptr().cast(), 0);
                    l.DrawInstanced(count as u32 + 1, 1, 0, 0);
                } else {
                    l.SetComputeRootDescriptorTable(0, table);
                    l.SetComputeRootUnorderedAccessView(1, out.GetGPUVirtualAddress());
                    l.SetComputeRoot32BitConstants(2, 2, k.as_ptr().cast(), 0);
                    l.Dispatch((count as u32 + 1).div_ceil(64), 1, 1);
                }
            }
            let (wrote, copied) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
            l.ResourceBarrier(&[crate::host::transition(&out, wrote, copied)]);
            l.CopyBufferRegion(&back, 0, &out, 0, size);
            l.Close().expect("the list closes");
            queue.ExecuteCommandLists(&[Some(l.cast().expect("a list"))]);
            queue.Signal(&fence, 1).expect("a signal");
            fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("the wait");
            d.GetDeviceRemovedReason().expect("the card is there");
            let got = mapped(&back);
            let mut compared = 0;
            for (n, case) in cases.iter().enumerate() {
                let &(_, lead, first, count, _) = case;
                let got = std::slice::from_raw_parts(got.add(n * ROOM as usize / 4), (count as usize + 1) * 3);
                for (i, &g) in got.iter().enumerate() {
                    let i = i as u64;
                    let want = if i < count * 3 { word(lead / 4 + first * 3 + i) } else { 0 };
                    assert_eq!(g, want, "word {i} of {case:?} (float, lead, first, count, vertex)");
                    compared += 1;
                }
            }
            eprintln!("{} views, {compared} words right", cases.len());
        }
    }
}
