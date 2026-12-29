//! The display planes of a present, drawn into the window's back buffer.
//!
//! The title hands the display one or two planes with each present
//! (`frame_end`): its back buffer, and, where its video settings ask for a
//! user interface of its own size (its Series S preset does), a second
//! back buffer that its HUD phase draws the whole interface into: start
//! screen, menus, map, HUD (`pass_rphase_hud_postfx_q`; with one plane it
//! draws the interface into a target of its own and lays that over its
//! back buffer itself). Each plane covers the whole screen (the placement
//! it passes is the constant 0, 0, 1, 1) whatever its size, and the
//! console's display lays them over each other.
//!
//! Here the window's back buffer is the screen: every plane is drawn over
//! all of it, stretched if it is of another size, in the order the title
//! gives them, the first as it is and each later one blended over what is
//! there by its alpha. The blend takes the plane's colours as already
//! weighted by its alpha (one, one minus alpha): that is what blending
//! interface elements into a cleared target leaves in it.
//!
//! Not read in the title: the blend its own one-plane path uses for the
//! same picture, and the order under an HDR output mode, where `frame_end`
//! gives the interface first (the layer reports no such mode).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SOURCE: &str = r#"
Texture2D<float4> plane : register(t0);
SamplerState stretch : register(s0);
cbuffer Params : register(b0) {
    float exposure_mul;
    float paper_white_nits;
    uint flags;
    // Texels of the plane for each pixel it is drawn to. (One by one: a float2 here would start
    // the next register, past the root constants.)
    float texels_across;
    float texels_down;
};
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
float3 pq_to_linear(float3 pq) {
    float3 p = pow(max(pq, 0.0), 1.0 / 78.84375);
    float3 num = max(p - 0.8359375, 0.0);
    float3 den = max(18.8515625 - 18.6875 * p, 1e-6);
    return pow(num / den, 1.0 / 0.1593017578125) * 10000.0;
}
float3 linear_to_pq(float3 nits) {
    float3 y = saturate(nits / 10000.0);
    float3 p = pow(y, 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), 78.84375);
}
// The plane scaled down: the mean of a box around the pixel's middle, half a texel
// narrower than the texels the pixel stands for. At 2 to 1 and 1.5 to 1 that is what
// one bilinear sample gives, as sharp and no sharper; past 2 to 1 a sample would leave
// texels out (thin strokes break up), and the box leaves none.
float4 reduced(float2 uv) {
    uint2 size;
    plane.GetDimensions(size.x, size.y);
    float2 at = uv * float2(size);
    float2 reach = 0.5 * max(float2(texels_across, texels_down) - 0.5, 1.0);
    float2 from = at - reach, to = at + reach;
    int2 first = int2(floor(from)), last = int2(ceil(to)) - 1;
    float4 sum = 0.0;
    float weight = 0.0;
    for (int y = first.y; y <= last.y; y++) {
        for (int x = first.x; x <= last.x; x++) {
            float2 part = min(to, float2(x, y) + 1.0) - max(from, float2(x, y));
            float w = max(part.x, 0.0) * max(part.y, 0.0);
            sum += w * plane.Load(int3(clamp(int2(x, y), 0, int2(size) - 1), 0));
            weight += w;
        }
    }
    return sum / max(weight, 1e-6);
}
// The same box by the sampler, up to 2.5 texels for each pixel ([`Filter::Four`]): it meets three
// texels of an axis at most, the first two in one sample between them, the third in another.
float4 four(float2 uv) {
    uint2 size;
    plane.GetDimensions(size.x, size.y);
    float2 at = uv * float2(size);
    float2 reach = 0.5 * max(float2(texels_across, texels_down) - 0.5, 1.0);
    float2 from = at - reach, to = at + reach, first = floor(from);
    float2 a = first + 1.0 - from, b = min(to - (first + 1.0), 1.0), third = max(to - (first + 2.0), 0.0);
    float2 two = a + b, all = two + third;
    float2 p = (first + 0.5 + b / two) / float2(size), q = (first + 2.5) / float2(size);
    two /= all;
    third /= all;
    float4 sum = two.x * two.y * plane.SampleLevel(stretch, p, 0.0);
    [branch] if (max(third.x, third.y) > 0.0) {
        sum += third.x * two.y * plane.SampleLevel(stretch, float2(q.x, p.y), 0.0);
        sum += two.x * third.y * plane.SampleLevel(stretch, float2(p.x, q.y), 0.0);
        sum += third.x * third.y * plane.SampleLevel(stretch, q, 0.0);
    }
    return sum;
}
float4 shown(float4 col) {
    // flags & 2: SDR UI plane over HDR10 PQ back buffer
    if ((flags & 2u) != 0u) {
        float3 lin709 = pow(saturate(col.rgb), 2.2);
        float3 lin2020 = float3(
            0.6274039 * lin709.r + 0.3292830 * lin709.g + 0.0433131 * lin709.b,
            0.0690973 * lin709.r + 0.9195404 * lin709.g + 0.0113623 * lin709.b,
            0.0163914 * lin709.r + 0.0880133 * lin709.g + 0.8955953 * lin709.b
        );
        col.rgb = linear_to_pq(lin2020 * paper_white_nits);
        return col;
    }
    if (exposure_mul != 1.0) {
        if ((flags & 1u) != 0u) {
            col.rgb = linear_to_pq(pq_to_linear(col.rgb) * exposure_mul);
        } else {
            float3 lin = pow(max(col.rgb, 0.0), 2.2) * exposure_mul;
            col.rgb = pow(saturate(lin), 1.0 / 2.2);
        }
    }
    return col;
}
float4 texel(Corner c) : SV_Target {
    return shown(max(texels_across, texels_down) > 1.001 ? reduced(c.uv) : plane.Sample(stretch, c.uv));
}
float4 texel_four(Corner c) : SV_Target { return shown(four(c.uv)); }
float4 texel_one(Corner c) : SV_Target { return shown(plane.SampleLevel(stretch, c.uv, 0.0)); }
"#;

/// How a plane's texels are read for a pixel: the shader's box one by one, or what gives the same by the sampler
/// (within one step of 255, by its rounding).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Filter {
    Box,
    /// Up to four samples, up to 2.5 texels a pixel.
    Four,
    /// One sample is the box: up to 1.5 texels a pixel, where the box is one texel wide, and at 2 to 1 with the
    /// pixels' middles on the texels' corners.
    One,
}

impl Filter {
    /// For `texels` of the plane a pixel, drawn from `corner` of the target on.
    fn of(texels: [f32; 2], corner: [f32; 2]) -> Self {
        let one = |i: usize| texels[i] <= 1.5 || (texels[i] == 2.0 && corner[i].fract() == 0.0);
        match texels[0].max(texels[1]) {
            _ if one(0) && one(1) => Self::One,
            most if most <= 2.5 => Self::Four,
            _ => Self::Box,
        }
    }

    /// [`Self::of`] with `LARP_PLANE_SAMPLES=1`, else the box as before.
    fn chosen(texels: [f32; 2], corner: [f32; 2]) -> Self {
        static ON: OnceLock<bool> = OnceLock::new();
        let on = *ON.get_or_init(|| {
            let on = std::env::var("LARP_PLANE_SAMPLES").is_ok_and(|v| v.trim() == "1");
            if on {
                tracing::info!("present planes: scaled by the sampler where that gives the same (LARP_PLANE_SAMPLES)");
            }
            on
        });
        if on { Self::of(texels, corner) } else { Self::Box }
    }

    /// What `made` has for this filter, else for the box, which reads any size: a plane is not left out because the
    /// host refused one of the others.
    fn or_box<T>(self, mut made: impl FnMut(Self) -> Option<T>) -> Option<T> {
        made(self).or_else(|| if self == Self::Box { None } else { made(Self::Box) })
    }
}

/// Live exposure offset in EV (`LARP_EXPOSURE`, -2.0 to +2.0, 0.0 = off), stored as f32 bits.
static EXPOSURE_EV: AtomicU32 = AtomicU32::new(0);

/// Sets the live exposure offset in EV (clamped to `-2.0..=2.0`, 0.0 = off).
pub fn ask_exposure(ev: f64) {
    let clamped = if ev.is_finite() { (ev as f32).clamp(-2.0, 2.0) } else { 0.0 };
    EXPOSURE_EV.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Current exposure offset in EV.
pub fn exposure_ev() -> f32 {
    f32::from_bits(EXPOSURE_EV.load(Ordering::Relaxed))
}

/// Whether a non-zero exposure offset is currently active.
pub(crate) fn exposure_active() -> bool {
    exposure_ev().abs() > 1e-4
}

/// Status string for the F10 settings menu.
pub fn exposure_status() -> String {
    let ev = exposure_ev();
    if ev.abs() <= 1e-4 {
        String::new()
    } else {
        let sign_ev = format!("{ev:+.2}");
        let mul = format!("{:.2}", ev.exp2());
        larp_core::i18n::format("status.exposure_active", &[&sign_ev, &mul])
    }
}

/// Views of planes, in a heap of ours used as a ring: a view lasts until
/// its list has run, and a present records one for each plane it draws.
const VIEWS: u32 = 64;

/// What the planes are drawn with: the heap of their views, the root
/// signature, and a pipeline for each back buffer format, blending or not,
/// and each filter (`None`: the host refused).
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, bool, Filter, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "present planes: nothing to draw them with, only the first is shown, if it has the window's size");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: 0,
                        Num32BitValues: 5,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameter, range and
        // sampler; the blob's bytes are used before it is dropped; plain
        // heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                made: Mutex::default(),
            })
        }
    }

    /// The pipeline that draws into a target of `format`, blending over it
    /// (`blend`) or not.
    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT, blend: bool, filter: Filter) -> Option<ID3D12PipelineState> {
        // (On the thread that presents, at the first use of each: the title's watchdog waits for it.)
        let _call = crate::stall::title_call(crate::stall::Making::Pipeline);
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, _, pipeline)) = made.iter().find(|m| (m.0, m.1, m.2) == (format.0, blend, filter)) {
            return pipeline.clone();
        }
        let pipeline = match self.make(device, format, blend, filter) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                let then = if filter == Filter::Box { "it is not shown" } else { "it is drawn texel by texel" };
                tracing::warn!(error = %e, format = format.0, blend, ?filter, "present planes: no pipeline to draw one, {then}");
                None
            }
        };
        made.push((format.0, blend, filter, pipeline.clone()));
        pipeline
    }

    fn make(&self, device: &ID3D12Device, format: DXGI_FORMAT, blend: bool, filter: Filter) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let entry = match filter {
            Filter::Box => s!("texel"),
            Filter::Four => s!("texel_four"),
            Filter::One => s!("texel_one"),
        };
        let ps = crate::host::compile(SOURCE, entry, s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: blend.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState(&desc)
        }
    }
}

/// Records into `list`, a list of the layer's own, the draw of `plane`
/// over all of `back`: `back` a render target of `size` and `format`,
/// `plane` readable by pixel shaders and viewed as `viewed`; blended over
/// what `back` holds (`blend`) or in place of it. The draw sets the list's
/// descriptor heap, root signature, pipeline, target, viewport, scissor
/// and topology and puts none of them back. False if nothing was drawn.
/// Computes an aspect-preserving viewport inside `buf` (`[buf_w, buf_h]`) for a window
/// client size `win` (`[win_w, win_h]`) so DWM's stretch onto 16:10 (`1920x1200`),
/// 21:9 (`3440x1440`), or 32:9 (`5120x1440`) monitors produces unstretched square pixels
/// with black letterbox/pillarbox bars (Issue #22). Returns `None` when the aspect ratio
/// already matches within 1% (all 16:9 monitors) or when `LARP_STRETCH=1` is set.
fn aspect_viewport_for(buf: [u32; 2], win: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    if buf[0] == 0 || buf[1] == 0 || win[0] == 0 || win[1] == 0 {
        return None;
    }
    let buf_ar = buf[0] as f32 / buf[1] as f32;
    let win_ar = win[0] as f32 / win[1] as f32;
    if (win_ar - buf_ar).abs() / buf_ar < 0.01 {
        return None;
    }
    let (bw, bh) = (buf[0] as f32, buf[1] as f32);
    let (x, y, w, h) = if win_ar < buf_ar {
        // Taller monitor (e.g. 1920x1200 16:10): letterbox top & bottom.
        let h = bh * (win_ar / buf_ar);
        (0.0, (bh - h) * 0.5, bw, h)
    } else {
        // Wider monitor (e.g. 3440x1440 21:9, 5120x1440 32:9): pillarbox left & right.
        let w = bw * (buf_ar / win_ar);
        ((bw - w) * 0.5, 0.0, w, bh)
    };
    Some(D3D12_VIEWPORT {
        TopLeftX: x,
        TopLeftY: y,
        Width: w,
        Height: h,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    })
}

/// `LARP_STRETCH=1`: the title's picture fills a window of another shape.
pub(crate) fn stretched() -> bool {
    static STRETCH: OnceLock<bool> = OnceLock::new();
    *STRETCH.get_or_init(|| std::env::var("LARP_STRETCH").is_ok_and(|v| v.trim() == "1"))
}

/// The part of a picture of `buf` the title's planes fill, if not all of it. A picture of the
/// window's own size ([`crate::picturesize`]) says so itself.
pub(crate) fn aspect_viewport(buf: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    if let Ok(at) = crate::picturesize::viewport(buf) {
        return at.map(|[x, y, w, h]| D3D12_VIEWPORT { TopLeftX: x, TopLeftY: y, Width: w, Height: h, MinDepth: 0.0, MaxDepth: 1.0 });
    }
    if stretched() {
        return None;
    }
    let win = crate::host::shown_client_size()?;
    aspect_viewport_for(buf, win)
}

pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
) -> bool {
    let target = host.rtv(0, Some(back), None);
    record_to(host, list, target, size, format, plane, viewed, blend)
}

/// As [`record`], into a render target view the caller made of the back
/// buffer: for a list of another thread's (AMD's swap chain's present
/// callback, `crate::fsrfg`), which must not share the host's views.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_to(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
) -> bool {
    let vp = aspect_viewport(size);
    let hdr = crate::hdr::hdr_active();
    let exposure_mul = if blend { 1.0f32 } else { exposure_ev().exp2() };
    let flags: u32 = if hdr && blend {
        2
    } else if hdr {
        1
    } else {
        0
    };
    draw(host, list, target, size, format, plane, viewed, Way { blend, exposure_mul, flags, vp, clear: !blend && vp.is_some() })
}

/// Records into `list` the draw of `plane`, readable by pixel shaders and viewed as `viewed`, over
/// all of `to`, a render target of ours of `size` and of that format: its texels as they are,
/// scaled ([`crate::dlssfg`]'s copy of the interface). As [`record`] otherwise.
pub(crate) fn scaled(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    to: &ID3D12Resource,
    size: [u32; 2],
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
) -> bool {
    let way = Way { blend: false, exposure_mul: 1.0, flags: 0, vp: None, clear: false };
    draw(host, list, host.rtv(0, Some(to), None), size, viewed, plane, viewed, way)
}

/// How a plane is drawn: over what is there or in its place, the shader's exposure and flags, the
/// part of the target it fills (`None`: all), and whether the rest is made black first.
struct Way {
    blend: bool,
    exposure_mul: f32,
    flags: u32,
    vp: Option<D3D12_VIEWPORT>,
    clear: bool,
}

#[allow(clippy::too_many_arguments)]
fn draw(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    Way { blend, exposure_mul, flags, vp, clear }: Way,
) -> bool {
    let Some(pass) = pass(&host.device) else { return false };
    let vp = vp.unwrap_or(D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: size[0] as f32,
        Height: size[1] as f32,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    });
    // SAFETY: a live resource.
    let of = unsafe { plane.GetDesc() };
    let texels = [of.Width as f32 / vp.Width, of.Height as f32 / vp.Height];
    let filter = Filter::chosen(texels, [vp.TopLeftX, vp.TopLeftY]);
    let Some(pipeline) = filter.or_box(|filter| pass.pipeline(&host.device, format, blend, filter)) else { return false };
    let slot = pass.next.fetch_add(1, Ordering::Relaxed) % VIEWS;
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: viewed,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (slot * pass.step) as usize };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) };
    // SAFETY: an open list; a slot of our heap; live resources and objects
    // (the pass's own live as long as the process).
    unsafe {
        host.device.CreateShaderResourceView(plane, Some(&view), cpu);
        crate::shows::wrote(cpu, Some(plane), "as a pass's view of a plane");
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        let paper_white = crate::hdr::paper_white();
        let constants = [exposure_mul.to_bits(), paper_white.to_bits(), flags, texels[0].to_bits(), texels[1].to_bits()];
        list.SetGraphicsRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
        if clear {
            list.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0], None);
        }
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[vp]);
        list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        list.DrawInstanced(3, 1, 0, 0);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sampler_is_used_only_where_it_gives_the_box() {
        let of = |w: f32, h: f32, corner| Filter::of([3840.0 / w, 2160.0 / h], corner);
        let whole = [0.0, 0.0];
        assert_eq!(of(3840.0, 2160.0, whole), Filter::One);
        assert_eq!(of(2560.0, 1440.0, whole), Filter::One);
        assert_eq!(of(1920.0, 1080.0, whole), Filter::One);
        // At 2 to 1 a picture that begins within a pixel has its pixels' middles off the texels' corners.
        assert_eq!(of(1920.0, 1080.0, [0.0, 60.0]), Filter::One);
        assert_eq!(of(1920.0, 1080.0, [0.5, 0.0]), Filter::Four);
        assert_eq!(of(1818.0, 993.0, whole), Filter::Four);
        assert_eq!(of(1536.0, 864.0, whole), Filter::Four);
        assert_eq!(of(1280.0, 720.0, whole), Filter::Box);
        // Drawn larger: the sampler, as ever.
        assert_eq!(Filter::of([0.5, 0.5], [0.5, 0.0]), Filter::One);
    }

    #[test]
    fn a_refused_pipeline_gives_way_to_the_box() {
        for filter in [Filter::One, Filter::Four, Filter::Box] {
            assert_eq!(filter.or_box(Some), Some(filter), "none refused");
            assert_eq!(filter.or_box(|f| (f == Filter::Box).then_some(f)), Some(Filter::Box));
            let mut asked = Vec::new();
            assert_eq!(filter.or_box(|f| -> Option<()> { asked.push(f); None }), None);
            assert_eq!(asked.len(), if filter == Filter::Box { 1 } else { 2 }, "the box is asked for once");
        }
    }

    /// The shader's `four` against its box, along one axis: the weight each texel gets.
    #[test]
    fn four_samples_weigh_the_texels_as_the_box_does() {
        for step in 0..=100 {
            let texels = 1.5 + step as f64 / 100.0;
            for i in 0..200 {
                let at = 7.0 + i as f64 * 0.0517;
                let reach = 0.5 * (texels - 0.5).max(1.0);
                let (from, to) = (at - reach, at + reach);
                let first = from.floor();
                let boxed = |k: f64| (to.min(k + 1.0) - from.max(k)).max(0.0) / (to - from);
                let (a, b, third) = (first + 1.0 - from, (to - (first + 1.0)).min(1.0), (to - (first + 2.0)).max(0.0));
                let (two, all) = (a + b, a + b + third);
                // One sample at `first + 0.5 + b / two` gives the first texel 1 - b / two of itself.
                let got = [two / all * (1.0 - b / two), two / all * (b / two), third / all];
                for (k, got) in got.into_iter().enumerate() {
                    assert!((got - boxed(first + k as f64)).abs() < 1e-9, "{texels} texels a pixel at {at}, texel {k}");
                }
                assert!(boxed(first + 3.0) < 1e-9 && b >= -1e-12);
            }
        }
    }

    #[test]
    fn aspect_viewport_matches_16_9_and_letterboxes_16_10_and_21_9() {
        assert!(aspect_viewport_for([3840, 2160], [1920, 1080]).is_none());
        assert!(aspect_viewport_for([3840, 2160], [2560, 1440]).is_none());
        // 1920x1200 (16:10): letterboxed vertically so displayed image is 1920x1080
        let vp = aspect_viewport_for([3840, 2160], [1920, 1200]).unwrap();
        assert_eq!(vp.TopLeftX, 0.0);
        assert!((vp.Height - 1944.0).abs() < 0.5);
        assert!((vp.TopLeftY - 108.0).abs() < 0.5);
        // 3440x1440 (21:9): pillarboxed horizontally so displayed image is 2560x1440
        let uw = aspect_viewport_for([3840, 2160], [3440, 1440]).unwrap();
        assert_eq!(uw.TopLeftY, 0.0);
        assert!((uw.Width - 2857.67).abs() < 1.0);
    }
}
