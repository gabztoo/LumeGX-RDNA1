//! Records that leave outputs out hold, bit for bit, what those with all outputs hold of the rest: the
//! title's own mesh programs, each form run on the system's software device from the same made-up memory.

use super::*;
use crate::emit::host::Host;
use crate::emit::{HostShader, set_host_amd, set_host_barycentrics, set_host_half_adder, set_host_half_convert, set_host_max_wave};
use crate::emit::{set_host_native_half, set_host_ray_queries, set_host_rdna1, set_host_rdna2, set_host_vendor, translate_mesh_records};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

const VIEWS: u32 = 1_000_000;
const MEMORY: u64 = 16 << 20;
const RECORDS: u64 = 1 << 20;
const GROUPS: u32 = 2;

fn buffer(d: &ID3D12Device, bytes: u64, heap: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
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
    let state = match heap {
        D3D12_HEAP_TYPE_UPLOAD => D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_HEAP_TYPE_READBACK => D3D12_RESOURCE_STATE_COPY_DEST,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation.
    unsafe { d.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.unwrap();
    made.unwrap()
}

/// Words a program can live on: small numbers, and with `floats` those about one, which as an offset lead
/// nowhere: a program that takes one for its own ends the device, and runs once more without.
fn words(seed: &mut u64, n: usize, floats: bool) -> Vec<u32> {
    (0..n)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            let r = (*seed >> 32) as u32;
            match r & 7 {
                0..=2 => (r >> 8) % 96,
                3 => 0,
                _ if !floats => (r >> 8) & 0x3F3F,
                _ => ((r >> 8) as f32 / (1 << 22) as f32 - 2.0).to_bits(),
            }
        })
        .collect()
}

struct Bench {
    host: Host,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    at: u64,
    views: ID3D12DescriptorHeap,
    samplers: ID3D12DescriptorHeap,
    memory: ID3D12Resource,
    zeros: ID3D12Resource,
    out: ID3D12Resource,
    back: ID3D12Resource,
    other: ID3D12Resource,
}

impl Bench {
    fn new(floats: bool) -> Bench {
        let host = Host::new().unwrap();
        let d = host.device.clone();
        // SAFETY: plain creations and writes into what they made.
        unsafe {
            let memory = buffer(&d, MEMORY, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE);
            let mut p = std::ptr::null_mut();
            memory.Map(0, None, Some(&mut p)).unwrap();
            let fill = words(&mut 0x9E37_79B9_7F4A_7C15, MEMORY as usize / 4, floats);
            std::ptr::copy_nonoverlapping(fill.as_ptr(), p.cast(), fill.len());
            let heap = |kind, n, flags| -> ID3D12DescriptorHeap {
                d.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: n, Flags: flags, NodeMask: 0 }).unwrap()
            };
            let shown = D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE;
            let views = heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, VIEWS, shown);
            let step = d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let first = views.GetCPUDescriptorHandleForHeapStart();
            for i in 0..VIEWS as usize {
                // Each at another place of the memory.
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV {
                            FirstElement: (i as u64 * 64) % (MEMORY / 4 - (1 << 18)),
                            NumElements: 1 << 18,
                            StructureByteStride: 0,
                            Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        },
                    },
                };
                d.CreateShaderResourceView(&memory, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first.ptr + i * step });
            }
            let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            Bench {
                queue: d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap(),
                fence: d.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                at: 0,
                samplers: heap(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 2048, shown),
                zeros: buffer(&d, 1 << 16, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE),
                out: buffer(&d, RECORDS, D3D12_HEAP_TYPE_DEFAULT, uav),
                other: buffer(&d, RECORDS, D3D12_HEAP_TYPE_DEFAULT, uav),
                back: buffer(&d, RECORDS, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE),
                views,
                memory,
                host,
            }
        }
    }

    /// The records of `s` for [`GROUPS`] groups; none where the device has no pipeline for it, or did not outlive it.
    fn run(&mut self, s: &HostShader, user: &[u32]) -> Result<Vec<u32>, Not> {
        let (root, pso) = self.host.compute_pipeline(s).map_err(|_| Not::Made)?;
        let d = &self.host.device;
        // SAFETY: a list of ours over live objects, waited for before anything goes.
        unsafe {
            let alloc: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, &pso).unwrap();
            list.SetDescriptorHeaps(&[Some(self.views.clone()), Some(self.samplers.clone())]);
            list.SetComputeRootSignature(&root);
            let n = s.user_data_dwords().max(1);
            list.SetComputeRoot32BitConstants(0, n, user.as_ptr().cast(), 0);
            // The order of `Host::root_signature_for`.
            let mut roots: Vec<(u8, u8)> = s.root_cbvs.iter().map(|&r| (r, 0)).chain(s.root_srvs.iter().map(|&r| (r, 1))).collect();
            roots.extend(s.root_uavs.iter().map(|&r| (r, 2)));
            roots.sort_unstable();
            roots.dedup();
            let memory = self.memory.GetGPUVirtualAddress();
            for (i, &(slot, kind)) in roots.iter().enumerate() {
                let (param, at) = (i as u32 + 1, memory + u64::from(slot) * 65536);
                match (kind, slot) {
                    (0, _) => list.SetComputeRootConstantBufferView(param, at),
                    (1, _) => list.SetComputeRootShaderResourceView(param, at),
                    (_, SLOT_MESH_RECORDS) => list.SetComputeRootUnorderedAccessView(param, self.out.GetGPUVirtualAddress()),
                    // (Its place among the records: the start. A place of its own, zeros.)
                    _ => list.SetComputeRootUnorderedAccessView(param, self.other.GetGPUVirtualAddress()),
                }
            }
            for clear in [&self.out, &self.other] {
                for part in 0..RECORDS >> 16 {
                    list.CopyBufferRegion(clear, part << 16, &self.zeros, 0, 1 << 16);
                }
            }
            let to = |r: &ID3D12Resource, from, to| D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(r),
                        Subresource: 0,
                        StateBefore: from,
                        StateAfter: to,
                    }),
                },
            };
            let (copied, stored, read) =
                (D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
            list.ResourceBarrier(&[to(&self.out, copied, stored), to(&self.other, copied, stored)]);
            list.Dispatch(GROUPS, 1, 1);
            list.ResourceBarrier(&[to(&self.out, stored, read)]);
            list.CopyResource(&self.back, &self.out);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            self.at += 1;
            self.queue.Signal(&self.fence, self.at).unwrap();
            while self.fence.GetCompletedValue() < self.at {
                std::thread::sleep(std::time::Duration::from_micros(100));
            }
            let mut p = std::ptr::null_mut();
            if self.fence.GetCompletedValue() == u64::MAX || d.GetDeviceRemovedReason().is_err() || self.back.Map(0, None, Some(&mut p)).is_err() {
                return Err(Not::Lived);
            }
            let words = std::slice::from_raw_parts(p.cast::<u32>(), RECORDS as usize / 4).to_vec();
            self.back.Unmap(0, None);
            Ok(words)
        }
    }
}

#[derive(Debug, PartialEq)]
enum Not {
    Made,
    Lived,
}

fn hash_of(container: &[u8]) -> u64 {
    u64::from_be_bytes(blake3::hash(container).as_bytes()[..8].try_into().unwrap())
}

fn as_a_card() {
    use crate::emit::half_check::CardHalf;
    set_host_amd(true);
    set_host_vendor(Some(0x1002));
    set_host_rdna2(true);
    set_host_rdna1(true);
    set_host_max_wave(64);
    set_host_native_half(true);
    set_host_half_convert(CardHalf::Remainder, CardHalf::All);
    set_host_half_adder(true);
    set_host_barycentrics(false);
    set_host_ray_queries(false);
}

/// Both forms of one program, run and compared: the values compared and those of them that are not 0.
fn one(container: &[u8], keep: u128, floats: bool) -> Result<[u64; 2], Not> {
    as_a_card();
    let mut bench = Bench::new(floats);
    let of = |keep| with_records_keep(keep, || (mesh_record_layout(container).unwrap(), translate_mesh_records(container).unwrap()));
    let (all, less) = (of(None), of(Some(keep)));
    let name = hash_of(container);
    let user: Vec<u32> = words(&mut (name | 1), 256, true).into_iter().map(|w| if w < 96 { w } else { w % 4096 }).collect();
    let a = bench.run(&all.1, &user)?;
    let b = bench.run(&less.1, &user).unwrap_or_else(|e| panic!("{name:016x}: only the whole form ran: {e:?}"));
    let mut values = [0; 2];
    for group in 0..GROUPS {
        let record = |l: &MeshRecordLayout, w: &[u32], at: u32| w[(group * l.record_bytes() / 4 + at) as usize];
        // The counts, the indices and what is stored for each primitive.
        for at in 0..all.0.plane(false).0 {
            assert_eq!(record(&all.0, &a, at), record(&less.0, &b, at), "{name:016x}: dword {at}");
        }
        for (&c, &(plane, _)) in less.0.vertex_components.iter().zip(&less.0.vertex_places) {
            let whole = all.0.place_of(false, c).unwrap().0;
            for v in 0..all.0.max_vertices {
                let at = |l: &MeshRecordLayout, plane: u32| l.plane(false).0 + plane * l.max_vertices + v;
                let (x, y) = (record(&all.0, &a, at(&all.0, whole)), record(&less.0, &b, at(&less.0, plane)));
                assert_eq!(x, y, "{name:016x}: component {c} of vertex {v}");
                values[0] += 1;
                values[1] += u64::from(x != 0);
            }
        }
    }
    Ok(values)
}

/// `LARP_READS_FROM`: the cache's folder with `created-shaders.bin`; `LARP_READS_LIST`: the shipped list
/// (`larp-game`'s `mesh_reads.txt`); `LARP_READS_EVERY=<n>`: one program of n; `LARP_WARP=1`.
///
/// Each program has a process of its own (this test again, with `LARP_READS_ONE`): one that finds no way out
/// of a loop on such memory is ended with it.
#[test]
#[ignore = "a tool: needs the title's own programs"]
fn records_with_less_hold_the_same() {
    use std::io::{Read, Seek, SeekFrom};
    let (Some(from), Some(list)) = (std::env::var_os("LARP_READS_FROM"), std::env::var_os("LARP_READS_LIST")) else { return };
    assert!(std::env::var("LARP_WARP").is_ok_and(|v| v == "1"), "on the software device only");
    let path = std::path::Path::new(&from).join("created-shaders.bin");
    if let Ok(which) = std::env::var("LARP_READS_ONE") {
        let of: Vec<u128> = which.split(',').map(|w| w.parse().unwrap()).collect();
        let mut container = vec![0; of[1] as usize];
        let mut file = std::fs::File::open(path).unwrap();
        file.seek(SeekFrom::Start(of[0] as u64)).unwrap();
        file.read_exact(&mut container).unwrap();
        println!("\nONE {:?}", one(&container, of[2], of[3] == 1));
        return;
    }
    let every = std::env::var("LARP_READS_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let text = std::fs::read_to_string(list).unwrap();
    let mut keeps = std::collections::BTreeMap::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let mut words = line.split_whitespace();
        let mask = u128::from_str_radix(words.next().unwrap(), 16).unwrap();
        keeps.extend(words.map(|w| (u64::from_str_radix(w, 16).unwrap(), mask)));
    }
    let file = std::fs::read(&path).unwrap();
    let mut at = 8;
    let mut work = Vec::new();
    while let Some(len) = file.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize) {
        let Some(container) = file.get(at + 4..at + 4 + len) else { break };
        if let Some(keep) = keeps.get(&hash_of(container)) {
            work.push((at + 4, len, *keep));
        }
        at += 4 + len;
    }
    let work: Vec<_> = work.into_iter().step_by(every).collect();
    let (next, told) = (std::sync::atomic::AtomicUsize::new(0), std::sync::Mutex::new(Vec::new()));
    // What the process of one program said last; none if it took too long.
    let ask = |(at, len, keep): (usize, usize, u128), floats: bool| -> Option<String> {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["records_with_less_hold_the_same", "--ignored", "--nocapture"])
            .env("LARP_READS_ONE", format!("{at},{len},{keep},{}", u8::from(floats)))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        for _ in 0..400 {
            if child.try_wait().unwrap().is_some() {
                let out = child.wait_with_output().unwrap();
                let said = String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.strip_prefix("ONE ").map(str::to_owned));
                return Some(said.unwrap_or_else(|| format!("failed: {}", String::from_utf8_lossy(&out.stderr))));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        None
    };
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                while let Some(&of) = work.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    // With floats in memory; where the device does not outlive that, without.
                    let lived = |said: &Option<String>| said.as_ref().is_some_and(|s| s != "Err(Lived)");
                    let said = Some(ask(of, true)).filter(lived).unwrap_or_else(|| ask(of, false));
                    told.lock().unwrap().push(said);
                }
            });
        }
    });
    let (mut same, mut zeros, mut unmade, mut ended, mut values, mut failed) = (0, 0, 0, 0, [0u64; 2], Vec::new());
    for said in told.into_inner().unwrap() {
        match said.as_deref() {
            None | Some("Err(Lived)") => ended += 1,
            Some("Err(Made)") => unmade += 1,
            Some(said) => match said.strip_prefix("Ok([").and_then(|s| s.strip_suffix("])")).and_then(|s| s.split_once(", ")) {
                Some((all, not_zero)) => {
                    let [all, not_zero] = [all, not_zero].map(|n| n.parse::<u64>().unwrap());
                    same += 1;
                    zeros += usize::from(not_zero == 0);
                    values = [values[0] + all, values[1] + not_zero];
                }
                None => failed.push(said.to_owned()),
            },
        }
    }
    println!(
        "{} programs: {same} the same, {zeros} of them with nothing but zeros; {unmade} not made by this device, {ended} it did not outlive or \
         end; {} values, {} not 0; {} failed",
        work.len(),
        values[0],
        values[1],
        failed.len()
    );
    assert!(same > 0 && failed.is_empty(), "{}", failed.iter().take(5).cloned().collect::<String>());
}
