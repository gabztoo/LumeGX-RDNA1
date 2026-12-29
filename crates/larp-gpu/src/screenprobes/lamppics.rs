//! What each lamp's pictures let through of its light, for the lamps' level (`LARP_PROBE_LAMP_PICTURES=1`; off: every lamp
//! with a projector's picture counts for 0.3 of its light, whatever the picture).
//!
//! The title's light programs multiply a lamp's light by its projector's picture (a cube round a point or a tube, a flat one
//! before a spot or a rectangle), which fades to white near the lamp, and its diffuse light by its emitter's picture at a
//! strength of the lamp's own. The lamps' level takes the mean of each. The records name the pictures by their slots in the
//! title's view heap, so a small pass of its own runs ahead of the level's with that heap bound
//! (`screenprobes_lamppics.hlsl`), a group a lamp, every frame: the lamps change places in their list, and a picture may
//! have come from the disk since. The means lie behind what the light keeps ([`BYTES`] more of that buffer).

use super::*;

const SOURCE: &str = include_str!("../screenprobes_lamppics.hlsl");
/// 32 bytes a lamp, from [`SKY_BYTES`] on (the shader's `PICTURES_AT`).
pub(super) const BYTES: u64 = LAMPS_MOST as u64 * 32;

fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Whether it is asked for: the view heaps then say what kind of picture each slot shows (`crate::descriptor::host::pictures`).
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asked(std::env::var("LARP_PROBE_LAMP_PICTURES").ok().as_deref()))
}

/// Whether the light held takes them: the shader's `LAMP_PICTURES`, a `#define` of the pass's text.
pub(super) fn on() -> bool {
    static ON: PerLight<bool> = PerLight::new();
    *ON.get_or_init(|| {
        let on = wanted() && lamp_term();
        if on {
            tracing::info!("screen probes: a lamp with a picture counts for what its picture lets through, not for 0.3 (LARP_PROBE_LAMP_PICTURES)");
        }
        on
    })
}

/// What the buffer of what is kept has more for them (either light may make it).
pub(super) fn room() -> u64 {
    if wanted() { BYTES } else { 0 }
}

struct Pipe {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pipe {}
// SAFETY: as above.
unsafe impl Sync for Pipe {}

/// The pass's program. (The compiler takes a table of no given length only where it is told to, which [`crate::host::compile`]
/// does not.)
fn compiled() -> windows::core::Result<Vec<u8>> {
    unbounded(SOURCE, windows::core::s!("lamp_pictures"))
}
/// `entry` of `source`, which may take tables of no given length.
pub(super) fn unbounded(source: &'static str, entry: windows::core::PCSTR) -> windows::core::Result<Vec<u8>> {
    use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_ENABLE_UNBOUNDED_DESCRIPTOR_TABLES, D3DCompile};
    use windows::core::s;
    crate::ours::code(source, entry, s!("cs_5_1"), || {
        let (mut code, mut errors) = (None, None);
        // SAFETY: the source and names live through the call; out pointers ours; the blobs' own bytes.
        unsafe {
            let made = D3DCompile(source.as_ptr().cast(), source.len(), s!("larp"), None, None, entry, s!("cs_5_1"), D3DCOMPILE_ENABLE_UNBOUNDED_DESCRIPTOR_TABLES, 0, &mut code, Some(&mut errors));
            let bytes = |b: &windows::Win32::Graphics::Direct3D::ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()).to_vec();
            if let (Err(_), Some(errors)) = (&made, &errors) {
                tracing::warn!("screen probes: the pass over the title's pictures did not compile: {}", String::from_utf8_lossy(&bytes(errors)));
            }
            made?;
            Ok(bytes(&code.ok_or_else(windows::core::Error::empty)?))
        }
    })
}

/// Root parameters: 0 constants, 1 the records, 2 the means, 3 and 4 the view heap as flat pictures and as cubes, 5 what kind
/// of picture each of its slots shows.
fn made(device: &ID3D12Device) -> windows::core::Result<Pipe> {
    let (root, pso) = heap_pass(device, &compiled()?)?;
    Ok(Pipe { root, pso })
}
/// The same for a program with its bindings (the two tables are the whole heap, whatever kind of view the program takes).
pub(super) fn heap_pass(device: &ID3D12Device, code: &[u8]) -> windows::core::Result<(ID3D12RootSignature, ID3D12PipelineState)> {
    // (Unbounded: which slots are read is the records' to say.)
    let ranges = [1, 2].map(|space| D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: u32::MAX,
        BaseShaderRegister: 0,
        RegisterSpace: space,
        OffsetInDescriptorsFromTableStart: 0,
    });
    let table = |range: &D3D12_DESCRIPTOR_RANGE| D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: range } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let params = [
        crate::host::root_param_constants(0, 3),
        root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
        root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        table(&ranges[0]),
        table(&ranges[1]),
        root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
    ];
    let samplers = [(0, D3D12_TEXTURE_ADDRESS_MODE_CLAMP), (1, D3D12_TEXTURE_ADDRESS_MODE_BORDER)].map(|(register, edge)| D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: edge,
        AddressV: edge,
        AddressW: edge,
        BorderColor: D3D12_STATIC_BORDER_COLOR_TRANSPARENT_BLACK,
        MaxLOD: f32::MAX,
        ShaderRegister: register,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        ..Default::default()
    });
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: samplers.len() as u32,
        pStaticSamplers: samplers.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    // SAFETY: the description points at live parameters, ranges and samplers; the blob's bytes are used before it is dropped.
    unsafe {
        let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
        let pso = crate::pipeline::ours_compute(device, &root, bytes, code)?;
        Ok((root, pso))
    }
}

fn pipe(device: &ID3D12Device) -> Option<&'static Pipe> {
    static PIPE: OnceLock<Option<Pipe>> = OnceLock::new();
    PIPE.get_or_init(|| {
        made(device)
            .map_err(|e| tracing::error!("screen probes: the pass over the lamps' pictures could not be made ({e}); a lamp with one counts for 0.3 (LARP_PROBE_LAMP_PICTURES)"))
            .ok()
    })
    .as_ref()
}

pub(super) fn warm(device: &ID3D12Device) {
    if on() {
        pipe(device);
    }
}

/// The means of this frame's `lamps` (records, colours, count) into `sky`, the address of what the light keeps. The caller
/// binds its own heap and root signature after it, and waits before the means are read. Left out, the means kept are of
/// another frame, and the level takes 0.3.
pub(super) fn record(list: &HostList, device: &ID3D12Device, lamps: &(Words, Words, u32), sky: u64, frame: u32) {
    let Some(pipe) = pipe(device) else { return };
    let Some(heap) = crate::descriptor::picked_heap().and_then(|h| h.host()) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("screen probes: no view heap to find the lamps' pictures in yet; a lamp with one counts for 0.3 until there is (LARP_PROBE_LAMP_PICTURES)"));
        return;
    };
    // Without it no slot may be looked at.
    let (Some(kinds), Some(table)) = (heap.pictures_gpu(), heap.pictures_buffer()) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("screen probes: no memory for the table of what the title's slots show; a lamp with a picture counts for 0.3 (LARP_PROBE_LAMP_PICTURES)"));
        return;
    };
    list.keep(table);
    crate::cardzones::own(list, "layer: screen probes, lamps' pictures");
    let records = &lamps.0;
    let held = (records.len / LAMP_BYTES).min(u64::from(LAMPS_MOST)) as u32;
    // SAFETY: an open list; the title's view heap, whose slots keep what they show; live buffers the list holds (the caller).
    unsafe { measure(&list.list(), pipe, (&heap.heap, kinds), records.gpu(), sky + SKY_BYTES, [lamps.2.min(held), heap.title_null(), frame], held) };
}

/// # Safety
/// An open list; live buffers of 512 bytes (`records`) and 32 (`means`) for each of `held` lamps; `heap` shader visible, its
/// slots below the second constant valid, with the address of a byte for each of them and that one: the kind of view it is.
#[allow(clippy::too_many_arguments)]
unsafe fn measure(l: &ID3D12GraphicsCommandList, pipe: &Pipe, (heap, kinds): (&ID3D12DescriptorHeap, u64), records: u64, means: u64, constants: [u32; 3], held: u32) {
    // SAFETY: as the function's.
    unsafe {
        let views = heap.GetGPUDescriptorHandleForHeapStart();
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(&pipe.root);
        l.SetComputeRoot32BitConstants(0, 3, constants.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, records);
        l.SetComputeRootUnorderedAccessView(2, means);
        l.SetComputeRootDescriptorTable(3, views);
        l.SetComputeRootDescriptorTable(4, views);
        l.SetComputeRootShaderResourceView(5, kinds);
        l.SetPipelineState(&pipe.pso);
        l.Dispatch(held, 1, 1);
    }
}

#[cfg(test)]
mod tests {
    use windows::core::s;

    use super::super::worldcache::tests::{Card, bytes32, half_bits};
    use super::super::*;
    use super::{BYTES, asked, made, measure};
    use crate::descriptor::host::pictures::{CUBE, FLAT, NONE, OTHER};

    #[test]
    fn the_switch_is_off_unless_asked() {
        assert!(!asked(None) && !asked(Some("0")) && !asked(Some("")) && asked(Some(" 1 ")));
    }

    /// The pass asks what a slot shows before anything else touches it, behind real branches.
    #[test]
    fn no_slot_is_touched_before_its_kind_is_known() {
        let text = include_str!("../screenprobes_lamppics.hlsl").replace("\r\n", "\n");
        assert!(text.contains(&format!("kind != (cube ? {CUBE}u : {FLAT}u)")));
        // (Two declarations, two sizes, three taps.)
        assert_eq!(text.matches("_pictures[").count(), 7);
        let sizes = text.find("float size_of(").expect("the sizes");
        assert!(text[sizes..].find("kinds.Load").expect("the table") < text[sizes..].find("GetDimensions").expect("a size"));
        assert_eq!(text.matches("[branch] if (size > 0) {").count(), 2);
        assert!(text.contains("[branch] if (slot >= null_slot || kind != "));
    }

    #[test]
    fn the_means_lie_behind_what_is_kept() {
        let lamps = include_str!("../screenprobes_lamps.hlsli");
        assert!(lamps.contains(&format!("static const uint PICTURES_AT = {SKY_BYTES};")));
        assert!(BYTES == 384 * 32 && SKY_BYTES % 4 == 0);
    }

    /// `text` without what stands between `#ifdef LAMP_PICTURES` and its `#else` or `#endif`.
    fn without(text: &str) -> String {
        let (mut out, mut inside, mut other) = (String::new(), false, false);
        for line in text.split_inclusive('\n') {
            match line.trim() {
                "#ifdef LAMP_PICTURES" => inside = true,
                "#else" if inside => (inside, other) = (false, true),
                "#endif" if inside || other => (inside, other) = (false, false),
                _ if !inside => out.push_str(line),
                _ => {}
            }
        }
        out
    }

    /// Off, the programs are the code they were without the switch's lines; on, only the lamps' level is another.
    #[test]
    fn off_changes_no_program_and_on_the_level_alone() {
        let parts = ["KEPT_LIGHT", "STREET_LIGHT", "WORLD_CACHE", "OCC_OWN"];
        let off = source_with(true, false, &parts);
        let bare = without(&off);
        assert!(off.contains("#ifdef LAMP_PICTURES") && !bare.contains("#ifdef LAMP_PICTURES") && bare.contains("? PROJECTOR_SHARE : 1;"));
        let on = source_with(true, false, &["KEPT_LIGHT", "STREET_LIGHT", "WORLD_CACHE", "OCC_OWN", "LAMP_PICTURES"]);
        // (The trace, the filter and the exits, which take the compiler long, read no lamp.)
        let entries = [s!("lamp_level"), s!("trace_frame"), s!("place"), s!("sky_mean"), s!("keep_view")];
        let [off, bare, on] = [&off, &bare, &on].map(|t| crate::ours::codes(t, &entries, s!("cs_5_1")).expect("the entries compile"));
        for (i, entry) in entries.iter().enumerate() {
            // SAFETY: a static string.
            let name = unsafe { entry.to_string() }.unwrap_or_default();
            assert!(off[i] == bare[i], "{name}: off is not what it was");
            assert_eq!(on[i] != off[i], name == "lamp_level", "{name}");
        }
    }

    /// A texture of `faces` faces of 8 x 8, each of one colour a half: `texels` by face and column.
    fn picture(card: &Card, faces: u16, texel: impl Fn(u16, u32) -> [u8; 4]) -> ID3D12Resource {
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creations and copies on an open list.
        unsafe {
            card.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: 8,
                        Height: 8,
                        DepthOrArraySize: faces,
                        MipLevels: 1,
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut made,
                )
                .expect("a texture");
            let made = made.expect("a texture");
            for face in 0..faces {
                let mut rows = vec![0u8; 256 * 8];
                for (y, x) in (0..8usize).flat_map(|y| (0..8usize).map(move |x| (y, x))) {
                    rows[y * 256 + x * 4..][..4].copy_from_slice(&texel(face, x as u32));
                }
                let up = card.input(&rows);
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&made),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: u32::from(face) },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&up),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8G8B8A8_UNORM, Width: 8, Height: 8, Depth: 1, RowPitch: 256 },
                        },
                    },
                };
                card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                if face + 1 == faces {
                    card.list.ResourceBarrier(&[crate::host::transition(&made, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                }
                card.run();
            }
            made
        }
    }

    /// The light of lamp `x` on a surface before it, by the level's own function.
    const ASKED: &str = "
        // reach words in lamp_asked: lamps_held * 12
        // reach sky in lamp_asked: SKY_END + (defined(LAMP_PICTURES) ? lamps_held * 32 : 0)
        [numthreads(1, 1, 1)]
        void lamp_asked(uint3 id : SV_DispatchThreadID) {
            words.Store3(id.x * 12, asuint(lamp_light(id.x, float3(0, 0, -2), float3(0, 0, 1), true)));
        }";

    /// On the software device, from records to light: lamps two metres over a floor, alike but for their pictures.
    #[test]
    fn a_lamp_counts_for_what_its_picture_lets_through() {
        let card = Card::software();
        // The null slot is 7: a slot from there on is none.
        let heap: ID3D12DescriptorHeap = unsafe {
            // SAFETY: a plain creation.
            card.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 8,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .expect("a heap");
        // Faces of a level each, mean (0 + 51 + .. + 255) / 6 = 0.5; a flat one, half 0.8 red and half 0.4 red with green 1.
        let cube = picture(&card, 6, |face, _| [face as u8 * 51; 4]);
        let halves = picture(&card, 1, |_, x| if x < 4 { [204, 0, 0, 255] } else { [102, 255, 0, 255] });
        let white = picture(&card, 1, |_, _| [255; 4]);
        let bytes = card.input(&[255; 256]);
        let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV { NumElements: 64, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() } },
        };
        // SAFETY: slots of our heap; live textures.
        unsafe {
            let step = card.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let at = |k: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: heap.GetCPUDescriptorHandleForHeapStart().ptr + k * step };
            let flat = srv(DXGI_FORMAT_R8G8B8A8_UNORM, 0);
            for k in [0, 4, 7] {
                card.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&flat), at(k));
            }
            let six = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURECUBE,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { TextureCube: D3D12_TEXCUBE_SRV { MostDetailedMip: 0, MipLevels: 1, ResourceMinLODClamp: 0.0 } },
            };
            card.device.CreateShaderResourceView(&cube, Some(&six), at(1));
            card.device.CreateShaderResourceView(&halves, Some(&flat), at(2));
            card.device.CreateShaderResourceView(&white, Some(&flat), at(3));
            card.device.CreateShaderResourceView(&bytes, Some(&raw), at(5));
            // (A cube of which the table says that it is none: the table alone decides.)
            card.device.CreateShaderResourceView(&cube, Some(&six), at(6));
        }
        // What each slot shows, as the title's heap keeps it.
        let kinds = card.input(&[NONE, CUBE, FLAT, FLAT, NONE, OTHER, OTHER, NONE]);
        let pair = |lo: f32, hi: f32| half_bits(lo) as u32 | (half_bits(hi) as u32) << 16;
        // Type, projector's slot, emitter's and its strength of 255, second colour, whether the picture fades to white.
        let lamp = |kind: u32, a: u32, b: u32, strength: u32, tint: u32, fades: bool| {
            let mut r = [0u32; 128];
            r[3] = pair(0.0, 100.0);
            r[5] = pair(0.0, 0.0);
            r[6] = kind << 30 | u32::from(half_bits(-1.0));
            // A cone of 60 degrees half angle, its falloff over 0.5 to 1.
            r[7] = pair(2.0, -1.0);
            r[8] = pair(1.0, 0.0);
            r[10] = pair(0.5, 0.866);
            r[11] = pair(0.1, 0.1);
            r[12] = a;
            r[14] = 1f32.to_bits();
            r[16] = tint;
            r[19] = b;
            r[21] = strength << 9;
            r[22] = 100f32.to_bits();
            r[25] = if fades { 0.25f32.to_bits() } else { 0 };
            r[28] = pair(1.0, 1.0);
            r
        };
        let lamps = [
            lamp(0, 0, 0, 0, 0, false),
            lamp(0, 1, 0, 0, 0, false),
            lamp(0, 1, 0, 0, 0, true),
            lamp(0, 1, 1, 255, 0, false),
            lamp(0, 4, 0, 0, 0, false),
            lamp(0, 9, 0, 0, 0, false),
            lamp(1, 0, 0, 0, 0, false),
            lamp(1, 3, 0, 0, 0, false),
            lamp(1, 2, 0, 0, 0x0000_ff00, false),
            lamp(1, 0, 3, 128, 0, false),
            // Slots of another kind than the lamp's: a flat one for a point, a cube for a spot, a buffer for both, one the
            // table calls no cube, and a flat one for a point's emitter.
            lamp(0, 3, 0, 0, 0, false),
            lamp(1, 1, 0, 0, 0, false),
            lamp(0, 5, 0, 0, 0, false),
            lamp(1, 5, 0, 0, 0, false),
            lamp(0, 6, 0, 0, 0, false),
            lamp(0, 0, 3, 255, 0, false),
            // Past the frame's lamps: a leftover's slot is not read.
            lamp(0, 1, 0, 0, 0, false),
        ];
        let (held, live) = (lamps.len() as u32, lamps.len() as u32 - 1);
        let records = card.input(&bytes32(&lamps.concat()));
        let colours = card.input(&bytes32(&[1f32.to_bits(); 384 * 4]));
        let sky = card.buffer(&vec![0u8; (SKY_BYTES + BYTES) as usize]);
        let pipe = made(&card.device).expect("the pass");
        let text = |parts: &[&str]| format!("{}{ASKED}", source_with(false, false, parts));
        let (flat, own) = (card.pso(&text(&[]), s!("lamp_asked")), card.pso(&text(&["LAMP_PICTURES"]), s!("lamp_asked")));
        // SAFETY: live buffers.
        let gpu = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
        let light = |pso: &ID3D12PipelineState, frame: u32| {
            let words = card.buffer(&vec![0u8; 1024]);
            let (_, table) = card.pass.table(&card.device);
            let mut c = [0u32; CONSTANTS as usize];
            (c[0], c[18]) = (frame, held);
            // SAFETY: an open list; our heap, root signature and live buffers.
            unsafe {
                bind(&card.list, &card.pass, table, &[(P_WORDS, gpu(&words)), (P_SKY, gpu(&sky)), (P_LAMPS, gpu(&records)), (P_COLOURS, gpu(&colours))]);
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                card.list.SetPipelineState(pso);
                card.list.Dispatch(held, 1, 1);
            }
            card.uav_barrier();
            card.run();
            let got = card.read(&words, 0, u64::from(held) * 12);
            got.chunks_exact(12).map(|t| [0, 4, 8].map(|k| f32::from_le_bytes(t[k..k + 4].try_into().unwrap()))).collect::<Vec<_>>()
        };
        // SAFETY: an open list; live buffers and slots.
        unsafe { measure(&card.list, &pipe, (&heap, gpu(&kinds)), gpu(&records), gpu(&sky) + SKY_BYTES, [live, 7, 7], held) };
        card.uav_barrier();
        card.run();
        let (before, now, late) = (light(&flat, 7), light(&own, 7), light(&own, 8));
        assert!(before[0][0] > 0.0 && before[6][0] > 0.0, "{before:?}");
        let share = |l: &[[f32; 3]], i: usize| l[i].map(|v| v / before[if (6..10).contains(&i) || i == 11 || i == 13 { 6 } else { 0 }][0]);
        // (Between the halves of the flat one the filter mixes the two before the second colour is chosen: 0.03 there.)
        let near = |got: [f32; 3], want: [f32; 3]| got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.03);
        for (i, want) in [
            (0, [1.0; 3]),
            (1, [0.5; 3]),
            (2, [0.625; 3]),
            (3, [0.25; 3]),
            // A view of nothing and a slot past the title's: as before.
            (4, [0.3; 3]),
            (5, [0.3; 3]),
            (6, [1.0; 3]),
            (7, [1.0; 3]),
            // Its left half 0.8 of white, its right 0.4 of the second colour.
            (8, [0.4, 0.6, 0.4]),
            (9, [1.0; 3]),
            // Of another kind: as if it were not there.
            (10, [0.3; 3]),
            (11, [0.3; 3]),
            (12, [0.3; 3]),
            (13, [0.3; 3]),
            (14, [0.3; 3]),
            (15, [1.0; 3]),
            (16, [0.3; 3]),
        ] {
            assert!(near(share(&now, i), want), "lamp {i}: {:?}, not {want:?}", share(&now, i));
        }
        // Means of another frame are not read: as with the switch off.
        assert_eq!(late, before);
        assert!(near(share(&before, 1), [0.3; 3]) && near(share(&before, 3), [0.3; 3]));
    }
}
