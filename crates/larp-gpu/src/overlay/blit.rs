use crate::overlay::*;
pub(crate) use copy::record;

/// Makes the pipelines the pictures are drawn with ([`crate::ours::warm`]): whether one could be.
pub(crate) fn warm(host: &crate::host::Host) -> bool {
    blend::warm(host)
}

/// A painted picture blended over the back buffer by each pixel's alpha:
/// one triangle whose pixel shader reads the picture from a
/// buffer (after Darner's see-through pass, host/overlay.rs).
mod blend {
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::s;

    use crate::host::{Host, transition};

    const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), SRV(t0)"
cbuffer Set : register(b0) { uint left; uint top; uint pitch; uint linear_light; uint wide; uint high; uint pq; float paper_white; };
ByteAddressBuffer picture : register(t0); // reach: pitch * high
static const float PQ_M1 = 0.1593017578125, PQ_M2 = 78.84375;
static const float PQ_C1 = 0.8359375, PQ_C2 = 18.8515625, PQ_C3 = 18.6875;
static const float3x3 BT709_TO_BT2020 = {
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953,
};
[RootSignature(RS)]
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
[RootSignature(RS)]
float4 shade(float4 at : SV_Position) : SV_Target {
    // Kept inside the picture: helper lanes past its edge must not read
    // outside the buffer (a root view has no bounds check).
    uint2 p = uint2(clamp(int2(at.xy) - int2(left, top), int2(0, 0), int2(wide, high) - 1));
    uint word = picture.Load(p.y * pitch + p.x * 4);
    float4 c = float4(word & 255, (word >> 8) & 255, (word >> 16) & 255, word >> 24) / 255.0;
    if (linear_light != 0) {
        float3 lo = c.rgb / 12.92;
        float3 hi = pow((c.rgb + 0.055) / 1.055, 2.4);
        c.rgb = lerp(hi, lo, step(c.rgb, 0.04045));
    }
    if (pq != 0) {
        c.rgb = mul(BT709_TO_BT2020, pow(c.rgb, 2.2)) * (paper_white / 10000.0);
        float3 q = pow(saturate(c.rgb), PQ_M1);
        c.rgb = pow((PQ_C1 + PQ_C2 * q) / (1 + PQ_C3 * q), PQ_M2);
    }
    return c;
}
"#;

    struct Pass {
        root: ID3D12RootSignature,
        vs: Vec<u8>,
        ps: Vec<u8>,
        made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
    }
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Pass {}
    // SAFETY: as above.
    unsafe impl Sync for Pass {}

    fn pass(host: &Host) -> Option<&'static Pass> {
        static PASS: OnceLock<Option<Pass>> = OnceLock::new();
        // (Two programs read or compiled here, or waited for while [`warm`] does it: noted as in [`pipeline`].)
        let _call = crate::stall::title_call(crate::stall::Making::Pipeline);
        PASS.get_or_init(|| {
            let made = || -> windows::core::Result<Pass> {
                let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
                let ps = crate::host::compile(SOURCE, s!("shade"), s!("ps_5_1"))?;
                // SAFETY: the root signature is inside the pixel shader.
                let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, &ps[..])? };
                Ok(Pass { root, vs, ps, made: Mutex::default() })
            };
            made().inspect_err(|e| tracing::warn!(error = %e, "overlay: no blend pass, the menu is drawn solid")).ok()
        })
        .as_ref()
    }

    fn pipeline(host: &Host, pass: &Pass, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        // (The thread that presents stood here for half a minute on a player's PC, whose disk was behind by minutes. The
        // title's watchdog waits for what is made here, or being made by [`warm`].)
        let _call = crate::stall::title_call(crate::stall::Making::Pipeline);
        let mut made = pass.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, p)) = made.iter().find(|m| m.0 == format.0) {
            return p.clone();
        }
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_SRC_ALPHA,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ZERO,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 0x7,
            ..Default::default()
        };
        let mut formats = [DXGI_FORMAT(0); 8];
        formats[0] = format;
        // SAFETY: the description points at live data and never releases its pointer.
        let p = unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&pass.root),
                VS: code(&pass.vs[..]),
                PS: code(&pass.ps[..]),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: formats,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            host.device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
        }
        .inspect_err(|e| tracing::warn!(error = %e, format = format.0, "overlay: no blend pipeline for this format"))
        .ok();
        made.push((format.0, p.clone()));
        p
    }

    /// Whether the pipeline for `format` is there, without making it.
    #[cfg(test)]
    pub(super) fn made(host: &Host, format: DXGI_FORMAT) -> bool {
        pass(host).is_some_and(|p| p.made.lock().unwrap().iter().any(|m| m.0 == format.0 && m.1.is_some()))
    }

    fn takes(format: DXGI_FORMAT) -> bool {
        [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT]
            .contains(&format)
    }

    /// The pipelines for the formats a back buffer mostly has, made ahead of the first picture shown
    /// (`crate::ours::warm`): a notice may come when the PC is too short of memory to compile.
    pub(super) fn warm(host: &Host) -> bool {
        let Some(pass) = pass(host) else { return false };
        [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT]
            .iter()
            .fold(false, |any, &f| pipeline(host, pass, f).is_some() || any)
    }

    /// Whether a picture can be blended over a back buffer of `format`.
    pub(super) fn ready(host: &Host, format: DXGI_FORMAT) -> bool {
        takes(format) && pass(host).is_some_and(|p| pipeline(host, p, format).is_some())
    }

    /// Records `picture` (RGBA rows `pitch` bytes apart, `size` pixels)
    /// blended over `back` (a copy destination, left so) at `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        picture: &ID3D12Resource,
        pitch: u32,
        at: (u32, u32),
        size: (u32, u32),
    ) -> bool {
        if !takes(format) || at.0 >= width || at.1 >= height {
            return false;
        }
        let Some(pass) = pass(host) else { return false };
        let Some(pipeline) = pipeline(host, pass, format) else { return false };
        let rtv = host.rtv(0, Some(back), None);
        let linear = u32::from(format == DXGI_FORMAT_R16G16B16A16_FLOAT);
        let pq = u32::from(format == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active());
        let words = [at.0, at.1, pitch, linear, size.0.max(1), size.1.max(1), pq, crate::hdr::paper_white().to_bits()];
        let rect = RECT {
            left: at.0 as i32,
            top: at.1 as i32,
            right: (at.0 + size.0).min(width) as i32,
            bottom: (at.1 + size.1).min(height) as i32,
        };
        // SAFETY: an open list; live resources; the pass lives as long as the process.
        unsafe {
            list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            list.SetGraphicsRootSignature(&pass.root);
            list.SetPipelineState(&pipeline);
            list.SetGraphicsRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            list.SetGraphicsRootShaderResourceView(1, picture.GetGPUVirtualAddress());
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[rect]);
            list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
            list.DrawInstanced(3, 1, 0, 0);
            list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
        }
        true
    }
}

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{PLACES, Panel, Place, SLOTS, Texel, corner_at, encode, inset_at, look_at, picture};

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and the number of the panel in
    /// it. A changed panel is drawn into a new buffer; the one before lives
    /// on with the lists that copy from it. Of a large one the card has a copy
    /// ([`on_card`]).
    struct Drawn {
        output: (u32, u32, i32),
        buffer: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
        card: Option<(ID3D12Resource, u64)>,
        number: u64,
        /// How far the picture stands in from the output's edges (the
        /// corner's panel).
        inset: u32,
        /// The buffer holds RGBA blended over the frame, not a texture copied.
        blend: bool,
    }

    /// From this size on a panel's picture is read from the card's own memory.
    const LARGE: u64 = 256 << 10;

    /// Copies `upload`, a panel's newly drawn picture of `size` bytes, into a
    /// buffer in the card's memory (`card`: the one of the panel before, if it has
    /// that size) in front of the panel's draw in `list`; what to read from then on.
    /// From the upload buffer every picture shown fetched it over the bus again:
    /// 4 bytes a pixel, twice a frame with frame generation. Lists that draw a
    /// panel run one after the other, so the one before is not read any more.
    fn on_card(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        upload: ID3D12Resource,
        size: u64,
        card: &mut Option<(ID3D12Resource, u64)>,
        used: &mut Vec<ID3D12Resource>,
    ) -> ID3D12Resource {
        if size < LARGE {
            return upload;
        }
        #[cfg(test)]
        if NEVER.load(std::sync::atomic::Ordering::Relaxed) {
            return upload;
        }
        if card.as_ref().is_none_or(|(_, made_for)| *made_for != size) {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of a buffer.
            let created = unsafe {
                host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)
            };
            let (Ok(()), Some(made)) = (created, made) else { return upload };
            crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &heap, &made);
            *card = Some((made, size));
        }
        let Some((card, _)) = card.as_ref() else { return upload };
        // SAFETY: an open list; both buffers hold `size` bytes. The card's is in the
        // common state between lists, as every buffer, and a copy's destination here.
        unsafe {
            list.CopyBufferRegion(card, 0, &upload, 0, size);
            list.ResourceBarrier(&[crate::host::transition(
                card,
                D3D12_RESOURCE_STATE_COPY_DEST,
                // (Its root view is seen by every stage: the pixel state alone is refused, id 538.)
                D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
        }
        used.push(upload);
        card.clone()
    }

    /// For the timing test: every picture from the upload buffer, as before.
    #[cfg(test)]
    pub(super) static NEVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    static DRAWN: [Mutex<Option<Drawn>>; 7] = [const { Mutex::new(None) }; 7];

    /// The buffer the panel at `place` is read from.
    #[cfg(test)]
    pub(super) fn buffer_at(place: Place) -> Option<ID3D12Resource> {
        DRAWN[place as usize].lock().unwrap().as_ref()?.buffer.as_ref().map(|b| b.0.clone())
    }

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    /// Records into `list` the copies of the panels shown into `back` (in
    /// the copy-destination state, `width` x `height` of `format`), drawing
    /// a panel first if it changed. Returns the buffers copied from, which
    /// the caller keeps until the list has run; `None` if nothing was
    /// recorded.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
                let ready = super::to_make_ready((width, height, format.0));
        if ready {
            // (once for an output, whether it can be made or not: it is tried again when shown)
            super::READY_FOR.store(super::output_key((width, height, format.0)), Ordering::Release);
        }
        let texel = texel(format)?;
        let mut buffers: Vec<ID3D12Resource> = Vec::new();
        for &place in &PLACES {
            let shows = super::drawn_beside(place, |p| SLOTS[p as usize].shown.load(Ordering::Acquire));
            if shows || (ready && place == Place::Memory) {
                let drawn = record_one(host, list, back, format, texel, width, height, place, shows, &mut buffers);
                buffers.extend(drawn);
            }
        }
        (!buffers.is_empty()).then_some(buffers)
    }

    /// [`record`] for the panel at `place`; not `shows`: drawn into its buffer only.
    #[allow(clippy::too_many_arguments)]
    fn record_one(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
        shows: bool,
        used: &mut Vec<ID3D12Resource>,
    ) -> Option<ID3D12Resource> {
        let mut drawn = DRAWN[place as usize].lock().unwrap_or_else(|e| e.into_inner());
        let output = (width, height, format.0);
        if drawn.as_ref().is_some_and(|d| d.output != output) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn { output, buffer: None, card: None, number: 0, inset: 0, blend: false });
        let look_of = |panel: &Panel| look_at(place, panel, (width, height), crate::host::shown_in());
        if let Some((number, picture, look)) = picture(place, d.number, (width, height), look_of) {
            if let Some(rgba) = picture.rgba.as_ref().filter(|_| super::blend::ready(host, format)) {
                let pitch = u64::from(picture.width) * 4;
                let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
                // SAFETY: the new buffer, mapped, holds the picture's rows; nothing reads it yet.
                unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr().cast::<u8>(), data, rgba.len() * 4) };
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: picture.width,
                        Height: picture.height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                };
                let size = pitch * u64::from(picture.height);
                d.buffer = Some((on_card(host, list, resource, size, &mut d.card, used), footprint));
                d.number = number;
                d.inset = 0;
                d.blend = true;
                return blended(host, list, back, format, width, height, place, d);
            }
            d.blend = false;
            let pitch = (picture.width as u64 * texel.bytes() as u64)
                .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
            let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: picture.width,
                    Height: picture.height,
                    Depth: 1,
                    RowPitch: pitch as u32,
                },
            };
            // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
            // picture's rows, and nothing reads it yet.
            unsafe { encode(&picture, texel, data, pitch as usize) };
            let size = pitch * u64::from(picture.height);
            d.buffer = Some((on_card(host, list, resource, size, &mut d.card, used), footprint));
            d.number = number;
            d.inset = inset_at(place, look.as_ref());
        }
        if !shows {
            return d.buffer.as_ref().map(|(buffer, _)| buffer.clone());
        }
        if d.blend {
            return blended(host, list, back, format, width, height, place, d);
        }
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        let (x, y) = corner_at(place, (width, height), (f.Width, f.Height), d.inset)?;
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list; the back buffer is a copy destination and
        // holds the footprint at (x, y); the caller keeps the buffer until
        // the list has run.
        unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
        Some(buffer.clone())
    }

    /// The painted picture in `d`, blended over the output: in its middle, or
    /// the popup in its place.
    #[allow(clippy::too_many_arguments)]
    fn blended(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
        place: Place,
        d: &Drawn,
    ) -> Option<ID3D12Resource> {
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        if f.Width > width || f.Height > height {
            return None;
        }
        let at = match place {
            Place::Popup => super::popup_at((width, height), (f.Width, f.Height)),
            _ => ((width - f.Width) / 2, (height - f.Height) / 2),
        };
        super::blend::draw(host, list, back, format, (width, height), buffer, f.RowPitch, at, (f.Width, f.Height))
            .then(|| buffer.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn meter(with_generated: Option<f64>) -> Panel {
        let times: VecDeque<f32> = (0..200).map(|i| if i % 40 == 0 { 38.0 } else { 6.9 + (i % 7) as f32 * 0.3 }).collect();
        perf::compact(&times, with_generated, Some(cpu::row(Some(37), &[20, 45, 71, 12, 96, 30], 6)), Some(97), 0)
    }

    /// What a notice is drawn with is there before the first one is shown.
    #[test]
    #[ignore = "needs a card"]
    fn the_pictures_pipelines_are_made_ahead() {
        let host = crate::host::host().expect("a host");
        assert!(warm(host));
        for format in [
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R10G10B10A2_UNORM,
        ] {
            assert!(blend::made(host, format), "{format:?}");
        }
    }

    /// The meter is small at every output: at the scale each height asks of
    /// it, it takes under a fifth of the width and a seventh of the height (a sixth with the row of
    /// frame generation's rate).
    /// The menu, a painted picture as large as the output, over a 4K picture: the
    /// card's time of a draw, with the picture in the PC's memory and on the card;
    /// and the same pixels from both.
    #[test]
    #[ignore = "needs a card"]
    fn the_menu_is_read_from_the_cards_memory() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let host = crate::host::host().expect("a host");
        let (w, h) = (3840u32, 2160u32);
        let texture = |state| {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(w),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            crate::dlssfg::texture(&desc, state).expect("a texture")
        };
        let back = texture(D3D12_RESOURCE_STATE_COPY_DEST);
        let paint = || super::show_painted(std::sync::Arc::new(|w, h| {
            Some((w, h, (0..w * h).map(|i| [i as u8, (i >> 8) as u8, (i >> 16) as u8, 200]).collect()))
        }));
        let mut pictures = Vec::new();
        for never in [true, false] {
            super::copy::NEVER.store(never, std::sync::atomic::Ordering::Relaxed);
            paint();
            let mut took = Vec::new();
            for _ in 0..12 {
                let mut keep = None;
                took.push(crate::fgclock::timed(host, |list| {
                    keep = super::record(host, list, &back, DXGI_FORMAT_R8G8B8A8_UNORM, w, h);
                }));
                assert!(keep.is_some());
            }
            println!("in the PC's memory {never}: first {:.2} ms, then {:.2?}", took[0], &took[6..]);
            pictures.push(crate::fgclock::read(host, &back, D3D12_RESOURCE_STATE_COPY_DEST));
        }
        super::hide();
        assert!(pictures[0].iter().any(|&b| b != 0));
        assert!(pictures[0] == pictures[1], "the two pictures differ");
    }

    /// The memory notice is made at a present before it shows, which draws nothing; shown, it is
    /// read from that same memory, with nothing made then.
    #[test]
    #[ignore = "needs a card"]
    fn the_memory_notice_makes_nothing_when_it_shows() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let host = crate::host::host().expect("a host");
        for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(w),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let back = crate::dlssfg::texture(&desc, D3D12_RESOURCE_STATE_COPY_DEST).expect("a texture");
            let present = || {
                let mut kept = None;
                crate::fgclock::timed(host, |list| {
                    kept = super::record(host, list, &back, DXGI_FORMAT_R8G8B8A8_UNORM, w, h);
                });
                (kept.unwrap_or_default(), crate::fgclock::read(host, &back, D3D12_RESOURCE_STATE_COPY_DEST))
            };
            let wanted = || super::wanted(w, h, DXGI_FORMAT_R8G8B8A8_UNORM.0);
            super::keep_ready(crate::pipeline::notice::memory_panel(str::to_owned));
            assert!(wanted());
            let (_, before) = present();
            let made = super::copy::buffer_at(super::Place::Memory).expect("made ahead");
            assert!(!wanted(), "made once, and nothing to draw");
            super::show_memory();
            let (used, after) = present();
            assert_eq!(used, [made], "{w}x{h}: read from what was made ahead, and only that");
            assert!(before != after, "{w}x{h}: it is seen");
            super::hide_memory();
            assert!(!wanted());
        }
        super::READY_FOR.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn the_compact_meter_is_small_at_1080_and_at_4k() {
        for (rate, share, (w, h)) in [(None, 7, (1920u32, 1080u32)), (None, 7, (2560, 1440)), (None, 7, (3840, 2160)),
            (Some(286.0), 6, (1920, 1080)), (Some(286.0), 6, (2560, 1440)), (Some(286.0), 6, (3840, 2160))]
        {
            let panel = meter(rate);
            let s = ((h as f32 / 1080.0 * 0.75 * 8.0).round() / 8.0).clamp(0.5, 4.0);
            let look = Look::corner(s);
            let (pw, ph) = size(&panel, &look);
            let (pw, ph) = (look.px(pw + 2 * 16), look.px(ph + 2 * 16));
            assert!(pw * 5 < w && ph * share < h, "{w}x{h}: {pw}x{ph}");
            let picture = raster(&panel, look);
            assert_eq!((picture.width, picture.height), (look.px(size(&panel, &look).0), look.px(size(&panel, &look).1)));
        }
    }

    use std::sync::atomic::Ordering;
    /// The outputs the notice is looked at on: 720p, 1080p, 4K and 21:9.
    const OUTPUTS: [(&str, u32, u32); 4] = [("720", 1280, 720), ("1080", 1920, 1080), ("2160", 3840, 2160), ("21x9", 3440, 1440)];

    fn by_height(h: u32) -> f32 {
        ((h as f32 / 1080.0 * 0.75 * 8.0).round() / 8.0).clamp(0.5, 4.0)
    }

    /// Where a corner panel's picture is on the output: left, top, right, bottom.
    fn stands(panel: &Panel, (w, h): (u32, u32), at: impl Fn((u32, u32), (u32, u32), u32) -> (u32, u32)) -> [u32; 4] {
        let look = fit_corner(panel, by_height(h), w, h).expect("fits");
        let of = size(panel, &look);
        let of = (look.px(of.0), look.px(of.1));
        let (x, y) = at((w, h), of, look.px(16));
        [x, y, x + of.0, y + of.1]
    }

    /// The notice is small, stands at the right edge, and is clear of the meter, of the popup in
    /// every place at its largest, of the picture's middle and of the title's foot and head.
    #[test]
    fn the_notice_is_small_and_out_of_the_way() {
        let meter = perf::compact(&(0..200).map(|_| 6.9).collect(), Some(286.0), Some(cpu::row(Some(37), &[40; 6], 6)), Some(97), 128);
        for (name, w, h) in OUTPUTS {
            for (which, panel) in crate::pipeline::notice::examples() {
                let n = stands(&panel, (w, h), notice_corner);
                assert!((n[2] - n[0]) * 3 < w && (n[3] - n[1]) * 14 < h, "{name} {which}: {n:?}");
                assert!(n[2] < w && n[0] * 100 > w * 62 && n[1] * 5 > h && n[3] * 2 < h, "{name} {which}: {n:?}");
                let clear = |o: [u32; 4]| n[2] <= o[0] || o[2] <= n[0] || n[3] <= o[1] || o[3] <= n[1];
                assert!(clear(stands(&meter, (w, h), |_, _, inset| (inset, inset))), "{name} {which}: the meter");
                // (its largest plate, with the room around it for its shadow)
                let popup = (712 * h / 1080, 192 * h / 1080);
                for at in [PopupAt::Bottom, PopupAt::Top, PopupAt::TopLeft, PopupAt::TopRight, PopupAt::BottomLeft, PopupAt::BottomRight] {
                    let (x, y) = popup_corner(at, (w, h), popup);
                    assert!(clear([x, y, x + popup.0, y + popup.1]), "{name} {which}: {at:?}");
                }
            }
        }
    }

    /// The notice that Windows is out of memory, in every language: whole, at the right edge, and
    /// clear of the popup, the meter and the title's foot.
    #[test]
    fn the_memory_notice_fits_in_every_language() {
        let meter = perf::compact(&(0..200).map(|_| 6.9).collect(), Some(286.0), Some(cpu::row(Some(37), &[40; 6], 6)), Some(97), 128);
        let text = |key: &str| larp_core::i18n::text(key).to_owned();
        let keys = crate::pipeline::notice::MEMORY.into_iter().chain(crate::pipeline::notice::MEMORY_LOW);
        assert!(keys.into_iter().all(|key| text(key) != key));
        assert_eq!(crate::pipeline::notice::MEMORY.len(), crate::pipeline::notice::MEMORY_LOW.len(), "as tall");
        for (name, w, h) in OUTPUTS {
            // (the widest it may be: `crate::pipeline::notice` tests the texts of every language against it)
            let panel = crate::pipeline::notice::memory_panel(|_| "m".repeat(crate::pipeline::notice::COLUMNS.into()));
            let n = stands(&panel, (w, h), notice_corner);
            assert!((n[2] - n[0]) * 3 < w && (n[3] - n[1]) * 7 < h && n[2] < w && n[3] * 2 < h, "{name}: {n:?}");
            let clear = |o: [u32; 4]| n[2] <= o[0] || o[2] <= n[0] || n[3] <= o[1] || o[3] <= n[1];
            assert!(clear(stands(&meter, (w, h), |_, _, inset| (inset, inset))), "{name}: the meter");
            let popup = (712 * h / 1080, 192 * h / 1080);
            for at in [PopupAt::Top, PopupAt::TopRight, PopupAt::BottomRight, PopupAt::Bottom] {
                let (x, y) = popup_corner(at, (w, h), popup);
                assert!(clear([x, y, x + popup.0, y + popup.1]), "{name}: {at:?}");
            }
        }
    }

    /// It is to be drawn once for each output before it is shown, and again with another text.
    #[test]
    fn the_memory_notice_is_made_ready_once_for_an_output() {
        let (a, b) = ((1920, 1080, 28), (2560, 1440, 28));
        assert!(!to_make_ready(a), "nothing to make before there is a notice");
        keep_ready(crate::pipeline::notice::memory_panel(str::to_owned));
        assert!(to_make_ready(a) && to_make_ready(b));
        READY_FOR.store(output_key(a), Ordering::Relaxed);
        assert!(!to_make_ready(a) && to_make_ready(b) && to_make_ready((1920, 1080, 24)));
        assert!(!SLOTS[Place::Memory as usize].shown.load(Ordering::Relaxed), "ready is not shown");
        READY_FOR.store(0, Ordering::Relaxed);
    }

    #[test]
    fn the_notice_gives_way_to_the_menu_and_the_progress() {
        let with = |others: &[Place]| drawn_beside(Place::Notice, |p| p == Place::Notice || others.contains(&p));
        assert!(with(&[]) && with(&[Place::Meter, Place::Corner, Place::Popup]));
        assert!(!with(&[Place::Middle]) && !with(&[Place::Top]));
        assert!(!drawn_beside(Place::Memory, |p| matches!(p, Place::Memory | Place::Middle)));
        assert!(drawn_beside(Place::Memory, |p| matches!(p, Place::Memory | Place::Meter)));
        assert!(!drawn_beside(Place::Notice, |_| false));
        assert!(drawn_beside(Place::Meter, |_| true));
    }

    /// Draws the notice in every form on a grey output of each size, beside the meter, in the
    /// language of `LARP_LANGUAGE`, to `LARP_METER_SHOT` (a folder) as .ppm files.
    #[test]
    #[ignore = "writes pictures; run with LARP_METER_SHOT"]
    fn notice_pictures() {
        let Some(dir) = std::env::var_os("LARP_METER_SHOT") else { return };
        larp_core::i18n::initialize(None);
        let times: VecDeque<f32> = (0..200).map(|i| if i % 40 == 0 { 38.0 } else { 6.9 + (i % 7) as f32 * 0.3 }).collect();
        let meter = perf::compact(&times, Some(286.0), Some(cpu::row(Some(37), &[20, 45, 71, 12, 96, 30], 6)), Some(97), 128);
        let memory = crate::pipeline::notice::memory_panel(|key| larp_core::i18n::text(key).to_owned());
        for (name, w, h) in OUTPUTS {
            for (which, notice) in crate::pipeline::notice::examples().into_iter().chain([("memory", memory.clone())]) {
                let mut output = vec![[96u8, 104, 112]; (w * h) as usize];
                let mut lay = |panel: &Panel, [x, y, ..]: [u32; 4]| {
                    let p = raster(panel, fit_corner(panel, by_height(h), w, h).expect("fits"));
                    for (n, row) in p.pixels.chunks(p.width as usize).enumerate() {
                        let at = ((y + n as u32) * w + x) as usize;
                        output[at..at + row.len()].copy_from_slice(row);
                    }
                };
                lay(&meter, stands(&meter, (w, h), |_, _, inset| (inset, inset)));
                lay(&notice, stands(&notice, (w, h), notice_corner));
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                ppm.extend(output.iter().flatten());
                std::fs::write(std::path::Path::new(&dir).join(format!("notice-{which}-{name}.ppm")), ppm).unwrap();
            }
        }
    }

    /// Draws the full panel's row of each light in the language of `LARP_LANGUAGE`, to `LARP_METER_SHOT` (a folder).
    #[test]
    #[ignore = "writes pictures; run with LARP_METER_SHOT"]
    fn light_pictures() {
        let Some(dir) = std::env::var_os("LARP_METER_SHOT") else { return };
        larp_core::i18n::initialize(None);
        let p = raster(&perf::lights(), Look::corner(1.0));
        let mut ppm = format!("P6\n{} {}\n255\n", p.width, p.height).into_bytes();
        ppm.extend(p.pixels.iter().flatten());
        std::fs::write(std::path::Path::new(&dir).join(format!("light-{}.ppm", larp_core::i18n::language())), ppm).unwrap();
    }

    /// Draws the meter at 1080 and 2160 rows to `LARP_METER_SHOT` (a folder) as .ppm files.
    #[test]
    #[ignore = "writes pictures; run with LARP_METER_SHOT"]
    fn meter_pictures() {
        let Some(dir) = std::env::var_os("LARP_METER_SHOT") else { return };
        for (name, s) in [("1080", 0.75f32), ("2160", 1.5)] {
            let p = raster(&meter(Some(286.0)), Look::corner(s));
            let mut ppm = format!("P6\n{} {}\n255\n", p.width, p.height).into_bytes();
            for px in &p.pixels {
                ppm.extend_from_slice(px);
            }
            std::fs::write(std::path::Path::new(&dir).join(format!("meter-{name}.ppm")), ppm).unwrap();
        }
    }

}
