//! The mean colour of pictures the title's materials name (`crate::swrt`, `colour`; `LARP_SWRT_LIGHT=title`): asked for by the thread
//! of our rays, worked out by a small pass with the title's view heap bound (`screenprobes_means.hlsl`), once for each picture, and
//! read back a few frames later. The processor cannot take them itself: the levels the title streams are kept on the card alone.

use super::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

const SOURCE: &str = include_str!("../screenprobes_means.hlsl");
/// Asks a frame, their words, and what comes back of each.
const MOST: usize = 128;
const WORDS: usize = 8;
const BACK: usize = 16;
/// A picture that is not there yet is asked for again after a while, so many times.
const AGAIN: Duration = Duration::from_millis(300);
const TRIES: u8 = 60;
/// The answers kept.
const KEPT: usize = 1 << 16;

/// Whether it is asked for: the view heaps then say what kind of picture each slot shows.
pub(crate) fn wanted() -> bool {
    crate::swrttitle::may()
}

/// A picture and what is asked of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Ask {
    /// Its slot of the title's view heap, and that slot's record then: another picture there later is another ask.
    pub(crate) slot: u32,
    pub(crate) record: [u64; 4],
    /// The shader's `how`, and the six words with it.
    pub(crate) how: [u32; 7],
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mean {
    Waits,
    /// Linear colour and alpha.
    Is([f32; 4]),
    /// There is no picture.
    None,
}

#[derive(Default)]
struct Asks {
    answers: HashMap<Ask, Option<[f32; 4]>>,
    known: HashSet<Ask>,
    line: VecDeque<(Ask, u8, Option<Instant>)>,
}
impl Asks {
    fn of(&mut self, ask: &Ask) -> Mean {
        match self.answers.get(ask) {
            Some(Some(m)) => Mean::Is(*m),
            Some(None) => Mean::None,
            None => {
                if self.known.insert(*ask) {
                    self.line.push_back((*ask, 0, None));
                }
                Mean::Waits
            }
        }
    }
    fn take(&mut self, now: Instant) -> Vec<(Ask, u8)> {
        let mut out = Vec::new();
        for _ in 0..self.line.len() {
            if out.len() == MOST {
                break;
            }
            let Some((ask, tries, from)) = self.line.pop_front() else { break };
            if from.is_some_and(|f| now < f) {
                self.line.push_back((ask, tries, from));
            } else {
                out.push((ask, tries));
            }
        }
        out
    }
    fn landed(&mut self, asked: &[(Ask, u8)], back: impl Fn(usize) -> [f32; 4], now: Instant) {
        if self.answers.len() > KEPT {
            // (What is still used is asked for again.)
            self.answers.clear();
        }
        for (i, &(ask, tries)) in asked.iter().enumerate() {
            let m = back(i);
            if m[3] >= 0.0 {
                self.answers.insert(ask, Some(m));
            } else if tries >= TRIES {
                self.answers.insert(ask, None);
            } else {
                self.line.push_back((ask, tries + 1, Some(now + AGAIN)));
                continue;
            }
            self.known.remove(&ask);
        }
    }
}
static ASKS: Mutex<Option<Asks>> = Mutex::new(None);
fn asks<R>(f: impl FnOnce(&mut Asks) -> R) -> R {
    f(ASKS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}
pub(crate) fn of(ask: &Ask) -> Mean {
    asks(|a| a.of(ask))
}
/// The answers there are, and the asks that wait.
pub(crate) fn told() -> (usize, usize) {
    asks(|a| (a.answers.len(), a.known.len()))
}

/// A frame's asks, back from the card once its list has run.
struct Landed(ID3D12Resource, Vec<(Ask, u8)>);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Landed {}
impl Drop for Landed {
    fn drop(&mut self) {
        let bytes = self.1.len() * BACK;
        let mut got = vec![[-1f32; 4]; self.1.len()];
        // SAFETY: our readback buffer of that many bytes, which nothing writes any more.
        unsafe {
            let mut data = std::ptr::null_mut();
            if self.0.Map(0, Some(&D3D12_RANGE { Begin: 0, End: bytes }), Some(&mut data)).is_ok() && !data.is_null() {
                std::ptr::copy_nonoverlapping(data.cast::<u8>(), got.as_mut_ptr().cast::<u8>(), bytes);
                self.0.Unmap(0, Some(&D3D12_RANGE::default()));
            }
        }
        asks(|a| a.landed(&self.1, |i| got[i], Instant::now()));
    }
}

struct Pipe {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pipe {}
// SAFETY: as above.
unsafe impl Sync for Pipe {}

/// Root parameters: 0 constants, 1 the asks, 2 the means, 3 and 4 the view heap as flat pictures and as lines, 5 what kind of
/// picture each of its slots shows.
fn made(device: &ID3D12Device) -> windows::core::Result<Pipe> {
    let code = lamppics::unbounded(SOURCE, windows::core::s!("picture_means"))?;
    let (root, pso) = lamppics::heap_pass(device, &code)?;
    Ok(Pipe { root, pso })
}
fn pipe(device: &ID3D12Device) -> Option<&'static Pipe> {
    static PIPE: OnceLock<Option<Pipe>> = OnceLock::new();
    PIPE.get_or_init(|| made(device).map_err(|e| tracing::error!("title light: the pass over the materials' pictures could not be made ({e}): surfaces are grey")).ok()).as_ref()
}

/// This frame's asks, if there are any. The caller binds its own heap and root signature after it.
pub(super) fn record(list: &HostList, device: &ID3D12Device) {
    if !crate::swrttitle::on() {
        return;
    }
    let asked = asks(|a| a.take(Instant::now()));
    if asked.is_empty() {
        return;
    }
    let back = |asked: Vec<(Ask, u8)>| asks(|a| asked.into_iter().rev().for_each(|(ask, tries)| a.line.push_front((ask, tries, Some(Instant::now() + AGAIN)))));
    let Some(pipe) = pipe(device) else { return };
    let heap = crate::descriptor::picked_heap().and_then(|h| h.host());
    let Some((heap, kinds, table)) = heap.and_then(|h| Some((h, h.pictures_gpu()?, h.pictures_buffer()?))) else { return back(asked) };
    let bytes = asked.len() * BACK;
    let (Some(input), Some(means), Some(home)) = (input(device, &asked), stateless(device, bytes as u64).ok(), rays::readback(device, bytes as u64)) else { return back(asked) };
    for held in [table, &input, &means] {
        list.keep(held);
    }
    crate::cardzones::own(list, "layer: title light, materials' colours");
    let l = &list.list();
    let Ok(list7) = l.cast::<ID3D12GraphicsCommandList7>() else { return back(asked) };
    // SAFETY: an open list; the title's view heap, whose slots keep what they show; live buffers the list holds.
    unsafe {
        measure(l, pipe, (&heap.heap, kinds), (&input, &means), [asked.len() as u32, heap.title_null()]);
        rays::wait(&list7, rays::SHADED, rays::COPIED_FROM);
        l.CopyBufferRegion(&home, 0, &means, 0, bytes as u64);
    }
    list.hold(Box::new(Landed(home, asked)));
}

fn words(asked: &[(Ask, u8)]) -> Vec<u32> {
    asked.iter().flat_map(|(a, _)| std::iter::once(a.slot).chain(a.how)).collect()
}
fn input(device: &ID3D12Device, asked: &[(Ask, u8)]) -> Option<ID3D12Resource> {
    let words = words(asked);
    debug_assert_eq!(words.len(), asked.len() * WORDS);
    let halves: Vec<u16> = words.iter().flat_map(|w| [*w as u16, (*w >> 16) as u16]).collect();
    title::upload(device, &halves).ok()
}

/// # Safety
/// An open list; live buffers of 32 and 16 bytes for each of the asks (the first constant); `heap` shader visible, its slots below
/// the second constant valid, with the address of a byte for each of them and that one: the kind of view it is.
unsafe fn measure(l: &ID3D12GraphicsCommandList, pipe: &Pipe, (heap, kinds): (&ID3D12DescriptorHeap, u64), (input, means): (&ID3D12Resource, &ID3D12Resource), constants: [u32; 2]) {
    // SAFETY: as the function's.
    unsafe {
        let views = heap.GetGPUDescriptorHandleForHeapStart();
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(&pipe.root);
        l.SetComputeRoot32BitConstants(0, 2, constants.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, input.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(2, means.GetGPUVirtualAddress());
        l.SetComputeRootDescriptorTable(3, views);
        l.SetComputeRootDescriptorTable(4, views);
        l.SetComputeRootShaderResourceView(5, kinds);
        l.SetPipelineState(&pipe.pso);
        l.Dispatch(constants[0], 1, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::super::worldcache::tests::{Card, bytes32};
    use super::super::*;
    use super::{Ask, Asks, KEPT, MOST, Mean, TRIES, made, measure, words};
    use crate::descriptor::host::pictures::{FLAT, LINE, NONE, OTHER};
    use std::time::{Duration, Instant};

    fn ask(slot: u32, how: [u32; 7]) -> Ask {
        Ask { slot, record: [7; 4], how }
    }

    #[test]
    fn a_picture_is_asked_for_once_and_again_while_it_is_not_there() {
        let (mut a, now) = (Asks::default(), Instant::now());
        for slot in 0..MOST as u32 + 5 {
            assert_eq!((a.of(&ask(slot, [0; 7])), a.of(&ask(slot, [0; 7]))), (Mean::Waits, Mean::Waits));
        }
        let first = a.take(now);
        assert_eq!((first.len(), a.line.len()), (MOST, 5));
        a.landed(&first, |i| if i == 3 { [-1.0; 4] } else { [i as f32; 4] }, now);
        assert_eq!((a.of(&ask(2, [0; 7])), a.of(&ask(3, [0; 7]))), (Mean::Is([2.0; 4]), Mean::Waits));
        assert_eq!(a.take(now).len(), 5);
        assert!(a.take(now).is_empty());
        // Later it is asked for again, and in the end not any more.
        let mut at = now;
        for _ in 0..TRIES {
            at += Duration::from_secs(1);
            let again = a.take(at);
            assert_eq!(again.len(), 1);
            a.landed(&again, |_| [-1.0; 4], at);
        }
        assert_eq!(a.of(&ask(3, [0; 7])), Mean::None);
        assert!(a.known.len() == 5 && a.answers.len() < KEPT);
    }

    /// Pictures of one row or one level, on the software device: a mean, the tints vertices name, a power, and slots not to be read.
    #[test]
    fn the_pass_takes_means_and_tints() {
        let card = Card::software();
        let made_of = |dimension, (w, h): (u64, u32), texels: &[[u8; 4]]| {
            let mut t: Option<ID3D12Resource> = None;
            // SAFETY: a plain creation, a copy on an open list.
            unsafe {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: dimension,
                    Width: w,
                    Height: h,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                card.device
                    .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut t)
                    .expect("a texture");
                let t = t.expect("a texture");
                let pitch = (w as usize * 4).next_multiple_of(256);
                let mut rows = vec![0u8; pitch * h as usize];
                for (i, c) in texels.iter().enumerate() {
                    rows[i / w as usize * pitch + i % w as usize * 4..][..4].copy_from_slice(c);
                }
                let up = card.input(&rows);
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&t),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let footprint = D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8G8B8A8_UNORM, Width: w as u32, Height: h, Depth: 1, RowPitch: pitch as u32 };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&up),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: footprint } },
                };
                card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                card.list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                card.run();
                t
            }
        };
        // Half red, half black; and a table of tints two rows high: its width, 513, says rows of 128 texels, four of them.
        let halves: Vec<[u8; 4]> = (0..64).map(|i| if i % 8 < 4 { [255, 0, 0, 255] } else { [0, 0, 0, 0] }).collect();
        let flat = made_of(D3D12_RESOURCE_DIMENSION_TEXTURE2D, (8, 8), &halves);
        let tints: Vec<[u8; 4]> = (0..513u32).map(|x| [(x / 128 * 51) as u8, (x % 128) as u8, 0, 255]).collect();
        let line = made_of(D3D12_RESOURCE_DIMENSION_TEXTURE1D, (513, 1), &tints);
        // SAFETY: a plain creation; slots of our heap; live textures.
        let heap: ID3D12DescriptorHeap = unsafe {
            let heap: ID3D12DescriptorHeap = card
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 6, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, NodeMask: 0 })
                .expect("a heap");
            let step = card.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let at = |k: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: heap.GetCPUDescriptorHandleForHeapStart().ptr + k * step };
            let two = srv(DXGI_FORMAT_R8G8B8A8_UNORM, 0);
            for k in [0, 3, 5] {
                card.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&two), at(k));
            }
            card.device.CreateShaderResourceView(&flat, Some(&two), at(1));
            card.device.CreateShaderResourceView(&flat, Some(&two), at(4));
            let one = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE1D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture1D: D3D12_TEX1D_SRV { MostDetailedMip: 0, MipLevels: 1, ResourceMinLODClamp: 0.0 } },
            };
            card.device.CreateShaderResourceView(&line, Some(&one), at(2));
            heap
        };
        let kinds = card.input(&[NONE, FLAT, LINE, FLAT, OTHER, NONE, 0, 0]);
        let bytes = |b: u8| u32::from_le_bytes([b; 4]);
        let f = f32::to_bits;
        let asked = [
            ask(1, [0; 7]),
            ask(2, [1, bytes(10), bytes(10), bytes(20), bytes(20), 2, 0]),
            // A row past the last is the last.
            ask(2, [1, bytes(0), bytes(0), bytes(0), bytes(0), 99, 0]),
            ask(1, [2, f(4.0), f(1.0), f(1.0), f(2.0), f(1.0), f(1.0)]),
            // A null view, one the table calls something else, the null slot, one past it, a line asked for its mean.
            ask(3, [0; 7]),
            ask(4, [0; 7]),
            ask(5, [0; 7]),
            ask(900, [0; 7]),
            ask(2, [0; 7]),
            // Alpha 1 and 0, half and half: nothing and all; with a constant that takes 0.7 off, two sevenths; with one that adds a half.
            ask(1, [3, 0, 0, 0, 0, 0, 0]),
            ask(1, [3, f(0.7), 0, 0, 0, 0, 0]),
            ask(1, [3, f(1.0), f(0.5), 0, 0, 0, 0]),
            // What is there of it, which is red alone.
            ask(1, [4, f(0.1), 0, 0, 0, 0, 0]),
        ]
        .map(|a| (a, 0));
        let pipe = made(&card.device).expect("the pass");
        let input = card.input(&bytes32(&words(&asked)));
        let means = card.buffer(&[0u8; 256]);
        // SAFETY: an open list; live buffers and slots.
        unsafe { measure(&card.list, &pipe, (&heap, kinds.GetGPUVirtualAddress()), (&input, &means), [asked.len() as u32, 5]) };
        card.uav_barrier();
        card.run();
        let got: Vec<[f32; 4]> = card.read(&means, 0, asked.len() as u64 * 16).chunks_exact(16).map(|m| std::array::from_fn(|k| f32::from_le_bytes(m[4 * k..][..4].try_into().unwrap()))).collect();
        let near = |g: [f32; 4], w: [f32; 4]| g.iter().zip(w).all(|(g, w)| (g - w).abs() < 0.03);
        for (i, want) in [
            (0, [0.5, 0.0, 0.0, 0.5]),
            (1, [102.0 / 255.0, 15.0 / 255.0, 0.0, 1.0]),
            (2, [153.0 / 255.0, 0.0, 0.0, 1.0]),
            (3, [8.0, 0.0, 0.0, 0.5]),
            (4, [-1.0; 4]),
            (5, [-1.0; 4]),
            (6, [-1.0; 4]),
            (7, [-1.0; 4]),
            (8, [-1.0; 4]),
            (9, [0.46, 0.46, 0.46, 1.0]),
            (10, [0.171, 0.171, 0.171, 1.0]),
            (11, [0.684, 0.684, 0.684, 1.0]),
            (12, [1.0, 0.0, 0.0, 1.0]),
        ] {
            assert!(near(got[i], want), "ask {i}: {:?}, not {want:?}", got[i]);
        }
    }
}
